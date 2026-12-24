use std::sync::Arc;

use crate::{
    dnf::{Package, Report},
    install::{Event, Source, Step},
};

#[derive(Clone, Default)]
pub enum Phase {
    #[default]
    Checking,
    Ready,
    Partial,
    Failed,
}

#[derive(Clone, Default)]
pub struct Updates {
    pub phase: Phase,
    pub packages: Arc<[Package]>,
    pub last_checked: Option<String>,
    pub warning: Option<String>,
    /// How the last installation went, one entry for each source it covers.
    pub install: Vec<(Source, Step)>,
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

    pub fn installing(&self) -> bool {
        self.install
            .iter()
            .any(|(_, step)| matches!(step, Step::Running(_)))
    }

    pub fn apply_install(&mut self, event: &Event) {
        let mut set = |wanted: Source, next: Step| {
            if let Some((_, step)) = self.install.iter_mut().find(|(s, _)| *s == wanted)
                && matches!(step, Step::Running(_))
            {
                *step = next;
            }
        };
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
            }
            Event::Refused(reason) => {
                self.install = vec![(Source::System, Step::Failed(reason.clone()))];
            }
            Event::Progress(source, line) => set(*source, Step::Running(line.clone())),
            Event::Finished(source, Ok(())) => set(*source, Step::Done),
            Event::Finished(source, Err(reason)) => set(*source, Step::Failed(reason.clone())),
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
        self.packages = packages.into();
        self.last_checked = Some(jiff::Zoned::now().strftime("%H:%M").to_string());
    }

    /// Drops Flatpak entries once the user turns those checks off.
    pub fn remove_flatpaks(&mut self) {
        if self.packages.iter().any(|package| package.app_id.is_some()) {
            let kept = self.packages.iter().filter(|p| p.app_id.is_none());
            self.packages = kept.cloned().collect();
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
pub fn package(name: &str) -> Package {
    Package {
        name: name.into(),
        arch: "x86_64".into(),
        version: "2.0-1.fc45".into(),
        repo: "updates".into(),
        app_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installation_runs_until_every_source_reports() {
        let mut state = Updates::default();
        state.finish(Report::Complete(vec![package("rpm")]));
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
    fn flatpaks_can_be_dropped_without_touching_packages() {
        let mut state = Updates::default();
        let app = Package {
            app_id: Some("org.example.App//stable".into()),
            ..package("app")
        };
        state.finish(Report::Complete(vec![package("rpm"), app]));
        state.remove_flatpaks();
        assert_eq!(&*state.packages, &[package("rpm")]);
    }

    #[test]
    fn checks_do_not_overlap_and_failures_preserve_the_last_results() {
        let mut state = Updates::default();
        assert!(state.checking());
        assert!(!state.begin());
        state.finish(Report::Complete(vec![package("firefox")]));
        assert_eq!(state.summary(), "1 update available");
        let checked = state.last_checked.clone().unwrap();

        assert!(state.begin());
        assert!(!state.begin());
        state.finish(Report::Failed("Repository unavailable".into()));
        assert_eq!(state.summary(), "Update check failed");
        assert_eq!(state.last_checked, Some(checked));
        assert_eq!(&*state.packages, &[package("firefox")]);

        assert!(state.begin());
        state.finish(Report::Complete(Vec::new()));
        assert_eq!(state.summary(), "All packages up to date");
        assert!(state.packages.is_empty());
        assert!(state.warning.is_none());
    }
}
