# SPDX-License-Identifier: GPL-3.0-or-later
# Build the payload on the target RPM distribution, then wrap it without
# modifying any ELF files or disclosing the private libraries as system APIs.
%global __os_install_post %{nil}
%global debug_package %{nil}
%global __provides_exclude_from ^/opt/radour/.*
%global __requires_exclude ^(libardour.*|libaudiographer|libevoral|libmidipp|libpbd|libptformat|libsuil|libtemporal)\\.so.*
Name: radour
Version: %{radour_version}
Release: 1
Summary: Digital audio workstation with the Radour GPUI editor
License: GPL-3.0-only
URL: https://github.com/deepson/radour
Source0: radour-%{version}-linux-x86_64.tar.xz
ExclusiveArch: x86_64
Requires: bash, python3, flac
Recommends: pipewire-jack-audio-connection-kit, xorg-x11-server-Xvfb, ffmpeg-free

%description
Independent Ardour fork with a Rust/GPUI editor and a local session engine.

%install
install -d %{buildroot}/opt %{buildroot}/usr/bin %{buildroot}/usr/share/applications
tar -xJf "%{SOURCE0}" -C %{buildroot}/opt
ln -s /opt/radour/run.sh %{buildroot}/usr/bin/radour
install -m644 %{buildroot}/opt/radour/radour.desktop %{buildroot}/usr/share/applications/

%files
/opt/radour
/usr/bin/radour
/usr/share/applications/radour.desktop
