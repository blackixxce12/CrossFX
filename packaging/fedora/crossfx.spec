# Fedora packaging for CrossFX (Fedora 43 and newer, and rawhide).
#
# Not older: Cargo.toml sets edition = "2024" and rust-version = "1.100.0". A release whose `rust`
# package is older builds with rustup instead (packaging/fedora/README.md).
#
# Build it with mock or rpmbuild; see packaging/fedora/README.md for the two commands and for
# how to feed this spec to COPR. The vendor tarball referenced as Source1 is not in the git
# tree — the README says how to produce it.
#
#
# WHY VENDORED DEPENDENCIES, AND WHY THE rust-packaging MACROS
#
# A Fedora reviewer will ask both questions, so: the dependency tree this application links is
# not available as packaged crates. eframe/egui 0.38, pipewire 0.10, ksni, rfd and resvg have
# no rust-*-devel packages in Fedora, so %%cargo_generate_buildrequires against
# %%{cargo_registry} cannot resolve and the package simply would not build. The guidelines
# allow an *application* to bundle its Rust dependencies, so this spec does that: `cargo vendor`
# output as Source1, %%cargo_prep -v vendor to point crates-io at it, and %%cargo_vendor_manifest
# to emit the `Provides: bundled(crate(...))` the guidelines require for bundling. (The spec
# stays ready for the other model: drop Source1, change %%cargo_prep, and add back
# %%generate_buildrequires when the crates land in Fedora.)
#
# The rust-packaging macros are used rather than a bare `cargo build` because they are what
# carries Fedora's build flags into the compiler: %%__cargo exports RUSTFLAGS=%%{build_rustflags}
# and CARGO_HOME=.cargo, and %%cargo_prep writes a `rpm` cargo profile with `strip = "none"` and
# debuginfo on, which is what lets the debuginfo and debugsource subpackages be generated at
# all. Reimplementing that by hand is how a package ends up shipping an unhardened, unstrippable
# binary.
#
# The one macro deliberately NOT used is %%cargo_install. It runs `cargo install --path .`, and
# the root of this repository is a *virtual* workspace manifest ([workspace] with seven members
# and no [package]), so that call fails with
#
#     error: found a virtual manifest at `.../Cargo.toml` instead of a package manifest
#
# The binary is therefore installed by hand out of the build directory, which this package has
# to have a manual %%install section for anyway: presets, icons, the desktop entry and the
# systemd user unit are not things %%cargo_install knows about.

# Run the workspace test suite during the build. Nothing in it touches the live PipeWire graph,
# the session bus or a user settings file, so it is safe inside a mock chroot. Disable with
# `--without check` for a faster local rebuild; a submission should leave it on.
%bcond check 1

# The package is crossfx because that is the program's one name: the executable, the Debian and
# Arch packages, the release tarballs and /usr/share/doc/crossfx all use it, and the file is
# crossfx.spec, the <name>.spec Fedora dist-git wants. The repository is CrossFX, and GitHub
# names the top directory of its archives after the repository, case and all, so Source0 unpacks
# into CrossFX-<version>: that is srcname, which %%prep gives %%autosetup.
%global srcname CrossFX
Name:           crossfx
Version:        1.3.4
Release:        1%{?dist}
Summary:        System-wide audio enhancement: EQ, ambience, surround, bass and dynamic boost

# The application itself is AGPL-3.0-or-later (see LICENSE). Its Rust dependencies are statically
# linked into the executable, so the effective license of the binary package is the conjunction
# of theirs with ours. The list below is what %%{cargo_license_summary} prints for the 0.4.0
# Cargo.lock: `cargo tree` over the workspace's normal (not build, dev or proc-macro) edges for
# every target, one `# {l}` line per crate, the deprecated "MIT/Apache-2.0" slash form rewritten
# to "MIT OR Apache-2.0", sorted and made unique. Neither rpm nor cargo2rpm was at hand when it was
# taken, so that pipeline was run by hand; run the same way on the 0.3.0 tree it gives, line for
# line, the list this spec carried for 0.3.0, which was cargo2rpm's own output, and
# `cargo metadata`'s resolve, walked over the same edges, names the same 26 expressions for 0.4.0.
#
# One expression left since 0.3.0: "BlueOak-1.0.0 OR MIT OR Apache-2.0", held by anymap3 alone,
# which came in through nnnoiseless -> easyfft -> generic_singleton. The RNNoise code is now
# vendored as the workspace member crossfx-rnnoise (BSD-3-Clause, which cargo tree lists like any
# other crate), which calls realfft directly and keeps easyfft for its tests only. None came in.
#
# # 0BSD OR MIT OR Apache-2.0
# # AGPL-3.0-or-later
# # Apache-2.0
# # Apache-2.0 AND MIT
# # Apache-2.0 OR GPL-2.0-only
# # Apache-2.0 OR MIT
# # Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT
# # BSD-2-Clause
# # BSD-2-Clause OR Apache-2.0 OR MIT
# # BSD-3-Clause
# # BSD-3-Clause OR Apache-2.0
# # BSD-3-Clause OR MIT OR Apache-2.0
# # BSL-1.0
# # ISC
# # MIT
# # MIT OR Apache-2.0
# # (MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0
# # (MIT OR Apache-2.0) AND Unicode-3.0
# # MIT OR Apache-2.0 OR LGPL-2.1-or-later
# # MIT OR Apache-2.0 OR Zlib
# # MIT OR Zlib OR Apache-2.0
# # MPL-2.0
# # Unlicense
# # Unlicense OR MIT
# # Zlib
# # Zlib OR Apache-2.0 OR MIT
#
# Two things the window embeds are not crates, and both are OFL-1.1, which the tag names already
# for egui's own default fonts: the Noto fallback faces and the Manrope interface faces from
# assets/fonts. Gilroy, the face of the original FxSound, is not in the tree: it is a commercial
# typeface, which the window uses only when the user adds files they licensed themselves.
#
# And one licence no crate declares: of the three faces egui's epaint_default_fonts compiles in,
# Hack is MIT and, for the Bitstream Vera Sans Mono it grew from, Bitstream-Vera, which that
# crate's "(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0" leaves out. The tag adds it.
#
# %%build re-runs %%{cargo_license_summary} on every build and prints it to the build log: if it
# stops matching this comment, the dependency tree moved and this tag has to be updated.
# LICENSE.dependencies, shipped in the package, carries the per-crate breakdown.
License:        %{shrink:
    AGPL-3.0-or-later AND
    (0BSD OR Apache-2.0 OR MIT) AND
    Apache-2.0 AND
    (Apache-2.0 OR Apache-2.0 WITH LLVM-exception OR MIT) AND
    (Apache-2.0 OR BSD-2-Clause OR MIT) AND
    (Apache-2.0 OR BSD-3-Clause) AND
    (Apache-2.0 OR BSD-3-Clause OR MIT) AND
    (Apache-2.0 OR GPL-2.0-only) AND
    (Apache-2.0 OR LGPL-2.1-or-later OR MIT) AND
    (Apache-2.0 OR MIT) AND
    (Apache-2.0 OR MIT OR Zlib) AND
    BSD-2-Clause AND
    BSD-3-Clause AND
    BSL-1.0 AND
    Bitstream-Vera AND
    ISC AND
    MIT AND
    (MIT OR Unlicense) AND
    MPL-2.0 AND
    OFL-1.1 AND
    Ubuntu-font-1.0 AND
    Unicode-3.0 AND
    Unlicense AND
    Zlib
    }
URL:            https://github.com/blackixxce12/CrossFX
Source0:        %{url}/archive/v%{version}/%{name}-%{version}.tar.gz
# `cargo vendor` output for the exact Cargo.lock in Source0. Not generated during the build,
# because an RPM build has no network; the maintainer produces it once per release and uploads
# it alongside the source tarball. packaging/fedora/README.md has the command.
Source1:        %{name}-%{version}-vendor.tar.xz

# %%cargo_prep -v, %%cargo_build and %%cargo_vendor_manifest all need at least version 24.
BuildRequires:  cargo-rpm-macros >= 24
# Cargo.toml declares `edition = "2024"` and `rust-version = "1.100.0"`. Naming the floor here
# turns "this Fedora's rustc is older than the workspace asks for" into a readable dependency
# error instead of a wall of compiler output halfway through the build.
BuildRequires:  rust >= 1.100.0
BuildRequires:  cargo >= 1.100.0
# libpipewire is the only C library the binary actually links (see the Requires comment below).
BuildRequires:  pkgconfig(libpipewire-0.3)
# Not optional and not transitively pulled in by anything else: the pipewire-sys build script
# runs bindgen, which fails with "Unable to find libclang" without it. Builds that appear to
# work without clang-devel are builds on a machine that happens to have clang for other reasons.
BuildRequires:  clang-devel
# %%{_userunitdir} and the %%systemd_user_* scriptlet macros.
BuildRequires:  systemd-rpm-macros
BuildRequires:  desktop-file-utils
# For `appstreamcli validate` in %%check, which the guidelines ask of every package that ships
# metainfo.
BuildRequires:  appstream

# No ExclusiveArch: rust_arches. rpm itself now depends on Rust (rpm-sequoia), so every Fedora
# architecture is a Rust architecture and rust-srpm-macros documents the tag as no longer needed.

# PipeWire is the audio backend, and this is a dependency on the *daemon*: the soname dependency
# on libpipewire-0.3.so.0 that rpm generates automatically only pulls in pipewire-libs.
Requires:       pipewire

# Everything below is opened with dlopen() at run time — by winit for the Wayland and X11
# backends, by glutin for EGL, by rfd for the portal file dialogs, and by fontdb for system
# faces. rpm's automatic dependency generator only sees DT_NEEDED entries, and `ldd` on the
# release binary lists nothing but libc, libm, libgcc_s and libpipewire-0.3, so these have to be
# spelled out by hand or the package installs cleanly and then dies at startup with a dlopen
# error. The list is not guesswork: it is the set of sonames the executable itself names, read
# back out of the built binary with `strings -a target/release/crossfx` and grepped for
# "lib*.so*". Re-run that after a dependency bump; it is the only thing that keeps this block
# honest.
Requires:       libwayland-client
Requires:       libwayland-egl
Requires:       libxkbcommon
Requires:       libglvnd-egl
# No libwayland-cursor: wayland-cursor is a pure-Rust reimplementation of it and the binary
# never names that soname. Same reason there is no libfontconfig and no libdecor.
#
# libdbus-1.so.3, dlopen'd by rfd's XDG desktop portal backend — the native file dialogs behind
# preset import and export. (ksni's tray and notify-rust's notifications go over zbus, which is
# pure Rust and speaks to the bus socket directly, so they need no library here.) Without it rfd
# falls back to shelling out to zenity, which Fedora does not install by default either.
Requires:       dbus-libs
# Owns /usr/share/dbus-1/services, where the D-Bus activation file goes.
Requires:       dbus-common
# Not libfontconfig.so — nothing links or dlopens it. This is for /etc/fonts, which the pure-Rust
# fontconfig-parser under fontdb reads to find the faces the SVG icons and labels are drawn with.
Requires:       fontconfig
Requires:       hicolor-icon-theme

# X11 is the fallback backend; CrossFX targets Wayland, so these are weak. libX11-xcb,
# libXrender and libxkbcommon-x11 are named by x11-dl and xkbcommon-dl next to libX11 itself and
# are just as dlopen'd. No libXrandr: winit drives RandR over XCB and the binary never names it.
Recommends:     libX11
Recommends:     libX11-xcb
Recommends:     libXcursor
Recommends:     libXi
Recommends:     libXrender
Recommends:     libxkbcommon-x11
Recommends:     libglvnd-glx
# Claiming the default sink goes through the session manager rather than PipeWire itself.
Recommends:     wireplumber
# Preset import and export use native file dialogs, which are an XDG portal call. The portal
# itself only routes the request: a *backend* has to implement the file chooser, and wlroots' own
# backend does not, so a bare compositor with only xdg-desktop-portal installed shows no dialog
# at all. Any of the three desktop backends will do; the GTK one is the smallest and works under
# every compositor. debian/control and the PKGBUILD name the same three.
Recommends:     xdg-desktop-portal
Recommends:     (xdg-desktop-portal-gtk or xdg-desktop-portal-kde or xdg-desktop-portal-gnome)
# The update check in Settings > Help, off until the user turns it on.
Suggests:       curl

%description
CrossFX is a Rust/egui port of FxSound, FxSound LLC's audio enhancer for Windows. It
inserts itself into the PipeWire graph as a virtual sink, so everything the system plays
passes through its DSP chain: a 10-band equalizer plus ambience, surround, dynamic boost and
bass effects, with the factory and bonus presets of the original. A second, input-side chain
does the same for a microphone, with a noise gate and RNNoise denoising.

It runs as a tray application, can claim the default sink for each direction on its own, and
ships a systemd user unit for starting with the session.


%prep
%autosetup -n %{srcname}-%{version} -p1 -a1
# -v vendor points [source.crates-io] at the tree Source1 just unpacked and puts cargo in
# offline mode. It also leaves Cargo.lock alone: %%cargo_prep only deletes the lock file in its
# system-registry mode, and a vendored build needs it to resolve the same versions that were
# vendored.
%cargo_prep -v vendor


%build
%cargo_build
# Printed into the build log so the License tag above can be checked against reality, and
# written out per crate so the package can ship the breakdown.
%{cargo_license_summary}
%{cargo_license} > LICENSE.dependencies
# Writes cargo-vendor.txt. Shipping that file under %%{_licensedir} (see %%files) is what makes
# rpm's cargo_vendor file attribute turn it into Provides: bundled(crate(...)) entries.
%cargo_vendor_manifest


%install
# See the header for why this is not %%cargo_install. %%cargo_build builds with `--profile rpm`,
# so the executable is target/rpm/crossfx; %%cargo_prep also leaves target/release as a symlink
# to target/rpm, and either path is the same file.
install -Dpm0755 target/rpm/crossfx %{buildroot}%{_bindir}/crossfx

# Factory and bonus presets. install_data_dirs (crates/crossfx-preset/src/lib.rs) looks under
# %%{_datadir}/crossfx/presets when the binary is installed rather than run out of a build tree.
# Only the .fac files: the original's BonusPresets folder also carries a zip of the same presets
# and a stray text file called MeaningfulPresets, and neither belongs in a package.
for dir in Factsoft BonusPresets; do
    install -Dpm0644 assets/presets/${dir}/*.fac \
        -t %{buildroot}%{_datadir}/crossfx/presets/${dir}
done

# The microphone presets are TOML rather than .fac, because they describe the input chain and a
# .fac has nowhere to put a gate threshold.
install -Dpm0644 assets/presets/Input/*.toml \
    -t %{buildroot}%{_datadir}/crossfx/presets/Input

# Named after the application id the window's app_id also is, so the compositor matches the
# window to this entry (StartupWMClass=io.github.blackixxce12.CrossFX).
install -Dpm0644 packaging/io.github.blackixxce12.CrossFX.desktop \
    %{buildroot}%{_datadir}/applications/io.github.blackixxce12.CrossFX.desktop

# So that `systemctl --user enable --now crossfx` works on an installed package instead of
# failing with "Unit not found".
install -Dpm0644 packaging/crossfx.service \
    %{buildroot}%{_userunitdir}/crossfx.service

# D-Bus activation: a call to io.github.blackixxce12.CrossFX starts CrossFX through that unit
# (SystemdService=crossfx.service).
install -Dpm0644 packaging/io.github.blackixxce12.CrossFX.service \
    %{buildroot}%{_datadir}/dbus-1/services/io.github.blackixxce12.CrossFX.service

# The application icon under the application id, the one name the desktop entry, the
# notifications (crates/crossfx-app/src/notify.rs) and the sound settings look it up by: drawn at
# each size (crates/crossfx-app/src/icon.rs), which crates/crossfx-app/tests/icons.rs checks every
# PNG against, and the drawing itself as the scalable icon.
install -Dpm0644 assets/icons/apps/crossfx-16.png \
    %{buildroot}%{_datadir}/icons/hicolor/16x16/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx-24.png \
    %{buildroot}%{_datadir}/icons/hicolor/24x24/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx-32.png \
    %{buildroot}%{_datadir}/icons/hicolor/32x32/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx-48.png \
    %{buildroot}%{_datadir}/icons/hicolor/48x48/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx-64.png \
    %{buildroot}%{_datadir}/icons/hicolor/64x64/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx-128.png \
    %{buildroot}%{_datadir}/icons/hicolor/128x128/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx-256.png \
    %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx-512.png \
    %{buildroot}%{_datadir}/icons/hicolor/512x512/apps/io.github.blackixxce12.CrossFX.png
install -Dpm0644 assets/icons/apps/crossfx.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.blackixxce12.CrossFX.svg

# The tray icon's three states. A StatusNotifier host resolves an icon *name* through the theme,
# so without these under hicolor's status context the tray shows a blank where the icon should be.
install -Dpm0644 assets/icons/status/io.github.blackixxce12.CrossFX-*.svg \
    -t %{buildroot}%{_datadir}/icons/hicolor/scalable/status

# The unit says Documentation=man:crossfx(1); shipping the page is what makes that line true.
# rpm compresses it, hence the glob in %%files.
install -Dpm0644 packaging/crossfx.1 %{buildroot}%{_mandir}/man1/crossfx.1

# AppStream metadata, validated in %%check.
install -Dpm0644 packaging/io.github.blackixxce12.CrossFX.metainfo.xml \
    %{buildroot}%{_metainfodir}/io.github.blackixxce12.CrossFX.metainfo.xml

# Parts compiled into the binary are not AGPL, and each licence makes shipping its text a
# condition of shipping the binary: the RNNoise code and model compiled in from
# crates/crossfx-rnnoise (BSD-3-Clause), the Noto fallback faces and the Manrope interface faces
# embedded in the window (both SIL OFL 1.1, each with its own notice), and the three faces of
# egui's epaint_default_fonts that eframe compiles in: Ubuntu Light (Ubuntu Font Licence 1.0),
# Hack (MIT, and the Bitstream Vera licence) and egui's icons, a subset of emoji-icon-font (MIT).
# LICENSE.dependencies only names licences, so the texts are shipped as %%license files, under the
# names every other package gives them: %%license on the source paths would install them as a bare
# COPYING and OFL.txt beside our own LICENSE.
cp -p crates/crossfx-rnnoise/COPYING COPYING.rnnoise
cp -p assets/fonts/OFL.txt OFL.noto
cp -p assets/fonts/OFL-Manrope.txt OFL.manrope
cp -p assets/fonts/UFL-Ubuntu.txt UFL.ubuntu
cp -p assets/fonts/MIT-Hack.txt MIT.hack
cp -p assets/fonts/MIT-emoji-icon-font.txt MIT.emoji-icons
# The notices of the Rust crates compiled in, generated from Cargo.lock by crossfx-app's
# tests/third_party_notices.rs. LICENSE.dependencies names their licences; this file has the texts,
# and %%license installs it from the source tree under its own name.


%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.blackixxce12.CrossFX.desktop
appstreamcli validate --no-net %{buildroot}%{_metainfodir}/io.github.blackixxce12.CrossFX.metainfo.xml
%if %{with check}
%cargo_test
%endif


# The unit is a *user* unit, so the user-scoped scriptlets. No %%systemd_requires: the macros
# guard on /usr/lib/systemd/systemd-update-helper being executable, and systemd's own file
# triggers handle the daemon reload.
#
# Deliberately no %%systemd_user_postun_with_restart: a running instance owns the virtual sink
# and the session's default-sink assignment, and restarting it mid-session to pick up a package
# upgrade would cut audio out from under whatever is playing. The user restarts it when they
# choose to.
%post
%systemd_user_post crossfx.service

%preun
%systemd_user_preun crossfx.service


%files
%license LICENSE
%license COPYING.rnnoise
%license OFL.noto
%license OFL.manrope
%license UFL.ubuntu
%license MIT.hack
%license MIT.emoji-icons
%license THIRD-PARTY-NOTICES.txt
%license LICENSE.dependencies
%license cargo-vendor.txt
%doc README.md
%doc ARCHITECTURE.md
%doc CHANGELOG.md
%doc NOTICE
# A Wayland client cannot grab global shortcuts, so the keybindings live in the compositor
# configuration and call back into the running instance; these two are the worked examples.
%doc packaging/hyprland.conf.example
%doc packaging/crossfx-autostart.desktop

%{_bindir}/crossfx
%{_datadir}/applications/io.github.blackixxce12.CrossFX.desktop
%dir %{_datadir}/crossfx
%dir %{_datadir}/crossfx/presets
%{_datadir}/crossfx/presets/Factsoft/
%{_datadir}/crossfx/presets/BonusPresets/
%{_datadir}/crossfx/presets/Input/
%{_datadir}/icons/hicolor/16x16/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/24x24/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/32x32/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/48x48/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/64x64/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/128x128/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/256x256/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/512x512/apps/io.github.blackixxce12.CrossFX.png
%{_datadir}/icons/hicolor/scalable/apps/io.github.blackixxce12.CrossFX.svg
%{_datadir}/icons/hicolor/scalable/status/io.github.blackixxce12.CrossFX-off.svg
%{_datadir}/icons/hicolor/scalable/status/io.github.blackixxce12.CrossFX-on.svg
%{_datadir}/icons/hicolor/scalable/status/io.github.blackixxce12.CrossFX-processing.svg
%{_mandir}/man1/crossfx.1*
%{_metainfodir}/io.github.blackixxce12.CrossFX.metainfo.xml
%{_userunitdir}/crossfx.service
%{_datadir}/dbus-1/services/io.github.blackixxce12.CrossFX.service


%changelog
* Wed Dec 30 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.3.5-1
- Update to 1.3.5: headphones can be tuned by ear, with a sweep and a tonal balance

* Mon Dec 28 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.3.4-1
- Update to 1.3.4: a fix for the echo canceller on Windows; nothing changes on Linux

* Mon Dec 28 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.3.3-1
- Update to 1.3.3: the microphone's calibration keeps its low cut under a low voice

* Mon Dec 28 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.3.2-1
- Update to 1.3.2: a fix for the microphone's calibration on Windows; nothing changes on Linux

* Mon Dec 28 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.3.1-1
- Update to 1.3.1: the visualizer's intensity, the reverb in the speed popup, a microphone that
  comes up after CrossFX is processed; on Windows dialogs in windows of their own, less echo after
  a pause and a steadier APO mode

* Fri Dec 25 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.3.0-1
- Update to 1.3.0: calibration and preset by application in APO mode on Windows, more microphones
  and a live meter for the microphone effect, a hearing check, correction with a measurement
  microphone's file, subwoofer alignment, a list of headphone profiles and new speed-mode options

* Tue Dec 22 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.2.2-1
- Update to 1.2.2: the chosen APO's action button stays reachable when the pointer moves
  below the rows, and pending APO rows are selectable

* Tue Dec 22 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.2.1-1
- Update to 1.2.1: Audio output and Audio input as independent choices on Windows, capture-only
  and render-only APO helper actions, honest Install driver and Remove driver, and the driver
  package placed with driver-bearing installers

* Tue Dec 22 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.2.0-1
- Update to 1.2.0: APO mode on Windows 11 for speakers and eligible microphones, preset by
  application, PC sound with the microphone, driver actions, calibration, themes, reverbs and
  assistant (MCP)

* Sun Dec 20 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.1.5-1
- Update to 1.1.5: the fixes a review of the whole code found, CrossFX asks before it steps aside
  for another sound processor, and an uninstall lowers a device that Level raised

* Sun Dec 13 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.1.4-1
- Update to 1.1.4: a check of the speakers' channels, and headphone profiles from AutoEq

* Sun Dec 13 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.1.3-1
- Update to 1.1.3: a sound a program cuts off no longer clicks, the equalizer's curve goes through
  its points, the language is picked from a list, the visualizer moves evenly, and the microphone
  calibration takes more into account

* Tue Dec 08 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.1.2-1
- Update to 1.1.2: the reverb of Slowed + Reverb ends with the sound that fed it, the microphone
  calibration judges the room under the voice and says when the microphone itself is the trouble, and
  a grey speed button says where to install the browser script

* Tue Dec 08 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.1.1-1
- Update to 1.1.1: global keyboard shortcuts through the desktop's portal, an update check that is
  off until it is switched on, a saved diagnostics file, a double-click that resets a slider, and the
  sound back on a device that went away and returned
- curl is an optional dependency: only the update check uses it

* Mon Dec 07 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.1.0-1
- Update to 1.1.0: speed modes for web players, per-lane ring counters in the status document;
  for Windows, FxSound LLC's driver in the installers, a sound-mode selector, echo cancellation for
  the microphone and a restart after a crash
- Install ARCHITECTURE.md and the NOTICE file beside the README

* Tue Nov 17 2026 CrossFX contributors <blackixxce12@users.noreply.github.com> - 1.0.0-1
- First release as CrossFX, for Linux and Windows; renamed from fxsound-linux, with no migration from 0.x
- Own icon; the Gilroy font is no longer shipped; the notices of RNNoise, of the built-in fonts and
  of the Rust crates compiled in (THIRD-PARTY-NOTICES.txt) are installed

* Wed Sep 30 2026 FxSound Linux port contributors <blackixxce12@users.noreply.github.com> - 0.5.0-1
- Update to 0.5.0

* Sun Sep 27 2026 FxSound Linux port contributors <blackixxce12@users.noreply.github.com> - 0.4.0-1
- Update to 0.4.0
- Install the manual page, the D-Bus activation file, the tray's status icons and the
  AppStream metainfo
- Ship the RNNoise and Noto licence texts as COPYING.rnnoise and OFL.noto
- Re-derive the License tag from the 0.4.0 dependency tree

* Mon Sep 21 2026 FxSound Linux port contributors <blackixxce12@users.noreply.github.com> - 0.3.0-1
- Initial Fedora packaging, for the 0.3.0 release
