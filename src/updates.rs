use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    dnf::Report,
    install::{Event, Source, Step},
    packages::Packages,
    progress::{self, Activity},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Checking,
    Ready,
    Partial,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Updates {
    pub phase: Phase,
    pub packages: Arc<Packages>,
    pub last_checked: Option<String>,
    pub warning: Option<String>,
    /// How the last installation went, one entry for each source it covers.
    pub install: Vec<(Source, Step)>,
    /// What DNF is doing with each package, while something installs.
    #[serde(default)]
    pub activity: Activity,
}

impl Updates {
    pub fn checking(&self) -> bool {
        matches!(self.phase, Phase::Checking)
    }

    pub fn begin(&mut self) -> bool {
        if self.checking() {
            return false;
        }
        self.phase = Phase::Checking;
        true
    }

    /// Whether RPMs and Flatpaks are waiting, when an installation can start at all.
    pub fn sources(&self) -> Option<(bool, bool)> {
        if self.checking() || self.installing() || self.packages.is_empty() {
            return None;
        }
        let system = self.packages.iter().any(|p| p.app_id.is_none());
        let flatpak = self.packages.iter().any(|p| p.app_id.is_some());
        Some((system, flatpak))
    }

    /// Everything there is to say, for the command line.
    pub fn report(&self) -> String {
        let mut lines = vec![self.summary()];
        lines.extend(self.warning.clone());
        for (source, step) in &self.install {
            let state = match step {
                Step::Running(line) => line.clone(),
                Step::Done => "Updates installed".into(),
                Step::Failed(reason) => reason.clone(),
            };
            lines.push(format!("{}: {state}", source.label()));
        }
        lines.extend(self.packages.iter().map(|pkg| match pkg.app_id {
            Some(_) => format!("  {}  {}  ({})", pkg.name, pkg.version, pkg.repo),
            None => format!("  {}.{}  {}", pkg.name, pkg.arch, pkg.version),
        }));
        if let Some(time) = &self.last_checked {
            lines.push(format!("Last checked at {time}"));
        }
        lines.join("\n")
    }

    pub fn installing(&self) -> bool {
        self.install
            .iter()
            .any(|(_, step)| matches!(step, Step::Running(_)))
    }

    pub fn apply_install(&mut self, event: &Event) {
        match event {
            Event::Started { system, flatpak } => {
                let line = match system {
                    true => "Waiting for authorization…",
                    false => "Starting…",
                };
                self.install = [(Source::System, system), (Source::Flatpak, flatpak)]
                    .into_iter()
                    .filter(|(_, wanted)| **wanted)
                    .map(|(source, _)| (source, Step::Running(line.into())))
                    .collect();
                self.activity = Activity::default();
            }
            Event::Refused(reason) => {
                self.install = vec![(Source::System, Step::Failed(reason.clone()))];
            }
            Event::Progress(Source::System, lines) => {
                let mut said = None;
                for line in lines.split(progress::SEPARATOR) {
                    said = self.activity.read(line).or(said);
                }
                if let Some(said) = said {
                    self.set_step(Source::System, Step::Running(said));
                }
            }
            Event::Progress(source, line) => self.set_step(*source, Step::Running(line.clone())),
            Event::Finished(source, Ok(())) => self.set_step(*source, Step::Done),
            Event::Finished(source, Err(reason)) => {
                self.set_step(*source, Step::Failed(reason.clone()))
            }
        }
        // The list comes back once everything is over.
        if !self.installing() {
            self.activity = Activity::default();
        }
    }

    /// Moves a source on, unless it has already finished.
    fn set_step(&mut self, wanted: Source, next: Step) {
        if let Some((_, step)) = self.install.iter_mut().find(|(s, _)| *s == wanted)
            && matches!(step, Step::Running(_))
        {
            *step = next;
        }
    }

    pub fn finish(&mut self, result: Report) {
        let (packages, phase, warning) = match result {
            Report::Complete(packages) => (packages, Phase::Ready, None),
            Report::Partial(packages, warning) => (packages, Phase::Partial, Some(warning)),
            Report::Failed(error) => {
                self.phase = Phase::Failed;
                self.warning = Some(error);
                return;
            }
        };
        self.phase = phase;
        self.warning = warning;
        self.packages = Arc::new(packages);
        self.last_checked = Some(jiff::Zoned::now().strftime("%H:%M").to_string());
    }

    /// Drops Flatpak entries once the user turns those checks off.
    pub fn remove_flatpaks(&mut self) {
        if self.packages.iter().any(|package| package.app_id.is_some()) {
            let kept = self.packages.iter().filter(|p| p.app_id.is_none());
            self.packages = Arc::new(kept.collect());
        }
    }

    pub fn summary(&self) -> String {
        if self.installing() {
            return "Installing updates…".into();
        }
        match self.phase {
            Phase::Checking => "Checking for updates…".into(),
            Phase::Failed => "Update check failed".into(),
            Phase::Partial => match self.packages.len() {
                1 => "1 update · partial results".into(),
                count => format!("{count} updates · partial results"),
            },
            Phase::Ready => match self.packages.len() {
                0 => "All packages up to date".into(),
                1 => "1 update available".into(),
                count => format!("{count} updates available"),
            },
        }
    }
}

#[cfg(test)]
pub fn package(name: &str) -> crate::packages::Package<'_> {
    crate::packages::Package {
        name,
        arch: "x86_64",
        version: "2.0-1.fc45",
        repo: "updates",
        app_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::Package;

    #[test]
    fn an_installation_runs_until_every_source_reports() {
        let mut state = Updates::default();
        state.finish(Report::Complete(vec![package("rpm")].into()));
        state.apply_install(&Event::Started {
            system: true,
            flatpak: true,
        });
        assert_eq!(state.summary(), "Installing updates…");
        state.apply_install(&Event::Progress(Source::System, "Downloading".into()));
        assert_eq!(state.install[0].1, Step::Running("Downloading".into()));
        state.apply_install(&Event::Finished(Source::System, Ok(())));
        // A line arriving late does not restart a finished step.
        state.apply_install(&Event::Progress(Source::System, "late".into()));
        assert_eq!(state.install[0].1, Step::Done);
        assert!(state.installing());
        state.apply_install(&Event::Finished(Source::Flatpak, Err("x".into())));
        assert!(!state.installing());
        assert_eq!(state.summary(), "1 update available");
    }

    #[test]
    fn progress_of_each_package_is_kept_while_installing() {
        let mut state = Updates::default();
        state.finish(Report::Complete(vec![package("rpm")].into()));
        state.apply_install(&Event::Started {
            system: true,
            flatpak: true,
        });
        let report = [
            "Downloading Packages:",
            "a-0:1-1.noarch 100% | 1 B/s | 2 MiB | 00m00s",
            "b-0:1-1.noarch 40% [== ] | 1 B/s | 1 MiB | ?",
        ]
        .join(progress::SEPARATOR);
        state.apply_install(&Event::Progress(Source::System, report));
        assert_eq!(state.activity.items.len(), 2);
        // One line about it all, not the last bar.
        assert_eq!(
            state.install[0].1,
            Step::Running("Downloading · 1 done".into())
        );
        // Flatpak's lines are not DNF's.
        state.apply_install(&Event::Progress(Source::Flatpak, "Updating 1/2…".into()));
        assert_eq!(state.activity.items.len(), 2);

        state.apply_install(&Event::Finished(Source::System, Ok(())));
        assert_eq!(state.activity.items.len(), 2, "Flatpak is still running");
        state.apply_install(&Event::Finished(Source::Flatpak, Ok(())));
        assert_eq!(state.activity, Activity::default());
    }

    #[test]
    fn the_report_and_sources_follow_the_state() {
        let mut state = Updates::default();
        assert_eq!(state.sources(), None, "Still checking");
        state.finish(Report::Complete(Packages::default()));
        assert_eq!(state.sources(), None, "Nothing listed");
        let app = Package {
            app_id: Some("org.example.App//stable"),
            repo: "Flatpak flathub",
            ..package("App")
        };
        state.finish(Report::Partial(
            vec![package("rpm"), app].into(),
            "Copr down".into(),
        ));
        assert_eq!(state.sources(), Some((true, true)));
        let report = state.report();
        assert!(report.starts_with("2 updates · partial results\nCopr down\n"));
        assert!(report.contains("\n  rpm.x86_64  2.0-1.fc45\n"));
        assert!(report.contains("\n  App  2.0-1.fc45  (Flatpak flathub)\n"));
        assert!(
            report
                .lines()
                .last()
                .unwrap()
                .starts_with("Last checked at")
        );

        state.apply_install(&Event::Started {
            system: true,
            flatpak: false,
        });
        assert_eq!(state.sources(), None);
        state.apply_install(&Event::Finished(Source::System, Err("broken".into())));
        assert!(state.report().contains("System packages: broken"));
    }

    #[test]
    fn flatpaks_can_be_dropped_without_touching_packages() {
        let mut state = Updates::default();
        let app = Package {
            app_id: Some("org.example.App//stable"),
            ..package("app")
        };
        state.finish(Report::Complete(vec![package("rpm"), app].into()));
        state.remove_flatpaks();
        assert_eq!(*state.packages, vec![package("rpm")].into());
    }

    #[test]
    fn checks_do_not_overlap_and_failures_preserve_the_last_results() {
        let mut state = Updates::default();
        assert!(state.checking());
        assert!(!state.begin());
        state.finish(Report::Complete(vec![package("firefox")].into()));
        assert_eq!(state.summary(), "1 update available");
        let checked = state.last_checked.clone().unwrap();

        assert!(state.begin());
        assert!(!state.begin());
        state.finish(Report::Failed("Repository unavailable".into()));
        assert_eq!(state.summary(), "Update check failed");
        assert_eq!(state.last_checked, Some(checked));
        assert_eq!(*state.packages, vec![package("firefox")].into());

        assert!(state.begin());
        state.finish(Report::Complete(Packages::default()));
        assert_eq!(state.summary(), "All packages up to date");
        assert!(state.packages.is_empty());
        assert!(state.warning.is_none());
    }
}
