Name:           azpinyin
Version:        %{?az_version}%{!?az_version:0.1.0}
Release:        1%{?dist}
Summary:        Lightweight offline Chinese Pinyin IME (Rust + Fcitx5)
License:        MITNC-1.0
URL:            https://github.com/azraelrabbit/azpinyin

Requires:       fcitx5
Recommends:     curl

%description
Offline Chinese Pinyin input method built in Rust with zero-copy mmap
dictionary and Octagram language model loading, per-window CN/EN state
memory, V-mode, OpenCC conversion, native Fcitx5 Wayland/X11 frontend,
and a browser-free pure-Rust settings application.

%install
mkdir -p %{buildroot}%{_bindir}
mkdir -p %{buildroot}%{_libdir}/fcitx5
mkdir -p %{buildroot}%{_datadir}/fcitx5/addon
mkdir -p %{buildroot}%{_datadir}/fcitx5/inputmethod
mkdir -p %{buildroot}%{_datadir}/azpinyin/data/raw
mkdir -p %{buildroot}%{_datadir}/applications
mkdir -p %{buildroot}/usr/lib/systemd/user
mkdir -p %{buildroot}%{_docdir}/%{name}

install -m 755 %{_sourcedir}/azpinyin-daemon %{buildroot}%{_bindir}/azpinyin-daemon
install -m 755 %{_sourcedir}/azpinyin-settings %{buildroot}%{_bindir}/azpinyin-settings
install -m 755 %{_sourcedir}/azpinyin.so %{buildroot}%{_libdir}/fcitx5/azpinyin.so
install -m 644 %{_sourcedir}/azpinyin-addon.conf %{buildroot}%{_datadir}/fcitx5/addon/azpinyin.conf
install -m 644 %{_sourcedir}/azpinyin.conf %{buildroot}%{_datadir}/fcitx5/inputmethod/azpinyin.conf
install -m 644 %{_sourcedir}/azpinyin-settings.desktop %{buildroot}%{_datadir}/applications/azpinyin-settings.desktop
install -m 644 %{_sourcedir}/azpinyin-daemon.service %{buildroot}/usr/lib/systemd/user/azpinyin-daemon.service
install -m 644 %{_sourcedir}/LICENSE %{buildroot}%{_docdir}/%{name}/LICENSE
install -m 644 %{_sourcedir}/THIRD_PARTY_NOTICES.md %{buildroot}%{_docdir}/%{name}/THIRD_PARTY_NOTICES.md

if [ -f %{_sourcedir}/azpinyin.azdict ]; then
  install -m 644 %{_sourcedir}/azpinyin.azdict %{buildroot}%{_datadir}/azpinyin/data/azpinyin.azdict
fi
if [ -f %{_sourcedir}/wanxiang-lts-zh-hans.gram ]; then
  install -m 644 %{_sourcedir}/wanxiang-lts-zh-hans.gram %{buildroot}%{_datadir}/azpinyin/data/raw/wanxiang-lts-zh-hans.gram
fi

%post
if command -v systemctl >/dev/null 2>&1; then
  systemctl --global enable azpinyin-daemon.service >/dev/null 2>&1 || true
fi

%preun
if [ $1 -eq 0 ]; then
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --global disable azpinyin-daemon.service >/dev/null 2>&1 || true
  fi
  pkill -x azpinyin-daemon >/dev/null 2>&1 || true
  pkill -x azpinyin-settings >/dev/null 2>&1 || true
fi

%files
%{_bindir}/azpinyin-daemon
%{_bindir}/azpinyin-settings
%{_libdir}/fcitx5/azpinyin.so
%{_datadir}/fcitx5/addon/azpinyin.conf
%{_datadir}/fcitx5/inputmethod/azpinyin.conf
%{_datadir}/applications/azpinyin-settings.desktop
/usr/lib/systemd/user/azpinyin-daemon.service
%{_datadir}/azpinyin/
%{_docdir}/%{name}/
