# Makes a package from a program that is already compiled and tested. In the directory of the repository:
#   rpmbuild -bb packaging/linux/desvio75.spec --build-in-place --define "app_version 1.2.3" --define "build 1"

# The package must have the same program file that the tests used.
%global debug_package %{nil}
%global __strip /bin/true

Name:           desvio75
Version:        %{app_version}
Release:        %{build}%{?dist}
Summary:        FM modulation monitor for RTL-SDR receivers
# The driver is GPL-2.0-or-later, and libusb is LGPL-2.1-or-later.
License:        GPL-3.0-or-later AND GPL-2.0-or-later AND LGPL-2.1-or-later
URL:            https://github.com/reztekado/desvio75
ExclusiveArch:  x86_64
Requires:       hicolor-icon-theme
# This package has the directory of the rules, and reads new rules automatically.
Requires:       systemd-udev
# The program opens the sound system only when it needs it.
Recommends:     alsa-lib
Recommends:     pipewire-libs

%description
Desvio75 measures FM broadcast signals with an RTL-SDR dongle, a sound card or a
file: deviation, MPX power, pilot, stereo, RDS, spectrum mask and more. A web
page on this computer shows the results.

%install
install -Dpm 0755 target/release/desvio75 %{buildroot}%{_bindir}/desvio75
install -Dpm 0644 packaging/linux/60-desvio75.rules %{buildroot}%{_udevrulesdir}/60-desvio75.rules
install -Dpm 0644 packaging/linux/desvio75.desktop %{buildroot}%{_datadir}/applications/desvio75.desktop
install -Dpm 0644 crates/mpx-server/assets/icon.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/desvio75.svg

%files
%license LICENSE
%doc README.md docs
%{_bindir}/desvio75
%{_udevrulesdir}/60-desvio75.rules
%{_datadir}/applications/desvio75.desktop
%{_datadir}/icons/hicolor/scalable/apps/desvio75.svg
