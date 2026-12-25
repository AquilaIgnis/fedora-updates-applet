%bcond check 1

Name:           fedora-updates-applet
Version:        1.0.1
Release:        1%{?dist}
Summary:        Tray applet that checks for package and Flatpak updates
# The License file. The licenses of the crates linked in are listed in LICENSE.dependencies.
License:        LicenseRef-DPL-6.6.6
URL:            https://github.com/AquilaIgnis/fedora-updates-applet
Source0:        %{name}-%{version}.tar.gz

# Little-endian 64-bit, which tests/binary.rs assumes.
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo-rpm-macros >= 26
BuildRequires:  rust >= 1.100
BuildRequires:  gcc
BuildRequires:  pkgconfig(fontconfig)
BuildRequires:  pkgconfig(freetype2)
BuildRequires:  pkgconfig(xcb)
BuildRequires:  pkgconfig(xkbcommon)
BuildRequires:  pkgconfig(xkbcommon-x11)
BuildRequires:  systemd-rpm-macros
BuildRequires:  desktop-file-utils
%if %{with check}
# The tests run a private bus and read the installed fonts.
BuildRequires:  binutils
BuildRequires:  dbus-daemon
BuildRequires:  fontconfig
BuildRequires:  font(:lang=en)
%endif

# Programs that are run.
Requires:       coreutils
Requires:       dnf5
Requires:       dnf5-plugins
Requires:       fontconfig
Requires:       polkit
Requires:       rpm
Requires:       systemd
# Loaded by the panel as it runs, so rpm does not find these by itself.
Requires:       libglvnd-egl%{?_isa}
Requires:       libwayland-client%{?_isa}
Requires:       libwayland-egl%{?_isa}
Requires:       vulkan-loader%{?_isa}
Requires:       font(:lang=en)
Recommends:     flatpak
Recommends:     mesa-vulkan-drivers%{?_isa}

%description
A tray applet, independent of the desktop and window manager, that checks Fedora
for package and Flatpak updates, lists them and installs them. It also switches
third-party and COPR repositories on and off.

It starts at login through an XDG autostart entry. A session that ignores those can
use the systemd user service instead:

    systemctl --user enable --now fedora-updates-applet.service

%prep
%autosetup -p1
%cargo_prep -N
# The crates are downloaded, so COPR needs "Enable internet access during builds".
sed -i 's/^offline = true$/offline = false/' .cargo/config.toml
%{__cargo} fetch --locked

%build
# Linking a program with link-time optimization takes over 8 GB, so one at a time.
%cargo_build -- --bin %{name}
%cargo_build -- --bin %{name}-panel
%{cargo_license_summary}
%{cargo_license} > LICENSE.dependencies

%install
# Not %%cargo_install: it rewrites Cargo.lock, then resolves and links everything again.
install -Dpm0755 -t %{buildroot}%{_bindir} target/rpm/%{name} target/rpm/%{name}-panel
# The unit in the source tree is for "cargo install".
install -d %{buildroot}%{_userunitdir}
sed 's|%%h/.cargo/bin|%{_bindir}|' data/%{name}.service \
    > %{buildroot}%{_userunitdir}/%{name}.service
install -Dpm0644 -t %{buildroot}%{_sysconfdir}/xdg/autostart data/%{name}.desktop
desktop-file-validate %{buildroot}%{_sysconfdir}/xdg/autostart/%{name}.desktop

%if %{with check}
%check
# With link-time optimization each test binary takes gigabytes to link, and they are linked at
# the same time, which runs a 30 GB machine out of memory. Nothing built here is shipped.
export CARGO_PROFILE_RPM_LTO=off
%cargo_test -- --locked -- --skip only_the_panel_links_the_windowing_libraries
# Only link-time optimization drops the panel's libraries from the applet, so the test skipped
# above is made here, on the applet that ships.
readelf -d %{buildroot}%{_bindir}/%{name} > applet.dynamic
if grep -E 'libxcb|libxkbcommon' applet.dynamic; then
    exit 1
fi
%endif

%post
%systemd_user_post %{name}.service

%preun
%systemd_user_preun %{name}.service

%postun
# Not restarted: the applet may be what is installing its own update.
%systemd_user_postun %{name}.service

%files
%license License LICENSE.dependencies
%doc README.md docs/commands.md docs/settings.md docs/styling.md
%{_bindir}/%{name}
%{_bindir}/%{name}-panel
%{_userunitdir}/%{name}.service
%config(noreplace) %{_sysconfdir}/xdg/autostart/%{name}.desktop
