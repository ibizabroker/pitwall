use super::{App, Row, System};

#[rustfmt::skip]
pub(super) const ROWS: &[Row] = &[
    ("cron,crond,CRON", "", System, "Scheduled jobs", "{name}", "Runs programs at set times."),
    ("kworker*,ksoftirqd*,kthreadd,rcu_*,migration/*,kswapd*,kcompactd*,irq/*,jbd2/*", "", System, "Linux core", "{name}", "Part of the system kernel."),
    ("systemd,init", "", System, "System starter", "{name}", "Starts and looks after other processes."),
    ("systemd-journald,rsyslogd", "", System, "Logs and reports", "{name}", "Records problems and system activity."),
    ("systemd-logind,gdm,gdm3,sddm,lightdm,agetty", "", System, "Sign-in", "{name}", ""),
    ("(sd-pam)", "", System, "Sign-in", "{name}", "Closes your sign-in when you log out."),
    ("systemd-udevd,udisksd,gvfs*", "", System, "Disks and devices", "{name}", ""),
    ("systemd-resolved,systemd-networkd,NetworkManager,wpa_supplicant,iwd,dhclient,dhcpcd,dnsmasq,avahi-daemon", "", System, "Networking", "{name}", ""),
    ("systemd-timesyncd,chronyd,ntpd", "", System, "Clock", "{name}", ""),
    ("systemd-oomd,earlyoom", "", System, "Memory guard", "{name}", "Closes programs when memory runs out."),
    ("dbus-daemon,dbus-broker*", "", System, "App messaging", "{name}", "Passes notices between apps."),
    ("Xorg,Xwayland,gnome-shell,kwin_wayland,kwin_x11,sway,Hyprland,mutter", "", System, "Window drawing", "{name}", "Draws everything you see on screen."),
    ("plasmashell,xfce4-panel,waybar", "", System, "Desktop panel", "{name}", ""),
    ("pipewire,pipewire-pulse,wireplumber,pulseaudio", "", System, "Sound", "{name}", ""),
    ("bluetoothd", "", System, "Bluetooth", "{name}", ""),
    ("polkitd,gnome-keyring-daemon,kwalletd*", "", System, "Security and privacy", "{name}", ""),
    ("tracker-miner*,tracker-extract*,baloo_file*", "", System, "Search indexing", "{name}", "Keeps search up to date."),
    ("packagekitd,snapd,flatpak*,apt,apt-get,dpkg,dnf,pacman", "", System, "Updates and installs", "{name}", ""),
    ("upowerd,power-profiles-daemon,thermald", "", System, "Power and temperature", "{name}", ""),
    ("cupsd,cups-browsed", "", System, "Printing", "{name}", ""),
    ("nautilus,dolphin,thunar", "", App, "Files", "{name}", "Shows your files."),
    ("nginx,httpd,apache2,caddy", "", App, "Web server", "{name}", ""),
];
