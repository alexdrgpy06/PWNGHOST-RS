#!/bin/bash
# bootlog.sh - Write a boot diagnostics dump to the boot partition, readable
# from any PC by pulling the SD card -- no SSH/network/serial console
# needed. Adapted from the from-scratch pi-gen build (pi-gen/stage5/
# 01-runtime-overlay) for two differences: this rebased image is
# bullseye-layout, so the boot partition mounts at /boot, not
# /boot/firmware (that convention is bookworm-only); and the USB gadget
# check below refers to this base image's own rpi-usb-gadget mechanism,
# not our usb-gadget-setup.service (which isn't installed here -- see
# README.md).

sleep 3
if mountpoint -q /boot; then
    LOG=/boot/bootlog.txt
else
    LOG=/var/log/bootlog.txt
fi
exec >> "$LOG" 2>&1

echo "=== Boot $(date) ==="
echo "Uptime: $(uptime)"
echo "--- Failed services ---"
systemctl list-units --failed
echo "--- pwnghost-rs ---"
systemctl status pwnghost-rs
echo "--- pwnghost-rs journal (last 40 lines) ---"
journalctl -u pwnghost-rs --no-pager -n 40
echo "--- SSH ---"
systemctl status ssh 2>/dev/null || systemctl status sshd 2>/dev/null
echo "--- USB gadget (rpi-usb-gadget, this base image's own mechanism -- not our own usb-gadget-setup.service) ---"
systemctl status rpi-usb-gadget 2>/dev/null || systemctl status usb-gadget 2>/dev/null || echo "no rpi-usb-gadget/usb-gadget unit found"
echo "--- USB gadget details (why COM4/unknown-device instead of usb0 network) ---"
echo "kernel cmdline (should carry dwc2 + a gadget module):"
cat /proc/cmdline
echo "loaded gadget modules:"
lsmod | grep -E 'dwc2|g_ether|g_serial|g_cdc|g_multi|libcomposite|usb_f_|u_ether' || echo "  (none of the expected gadget modules are loaded)"
echo "modules-load configuration:"
grep -Rss . /etc/modules-load.d/ /etc/modules 2>/dev/null | grep -iE 'dwc2|g_ether|g_serial|g_cdc|g_multi|libcomposite' || echo "  (no dwc2/g_* entries in modules-load.d or /etc/modules)"
echo "gadget net interface:"
ls -l /sys/class/net/ | grep -i usb || echo "  (no usbN interface -- the network gadget did not come up)"
echo "configfs usb_gadget (composite/libcomposite path, if used):"
ls -R /sys/kernel/config/usb_gadget/ 2>/dev/null || echo "  (no configfs gadget)"
echo "serial gadget tty (the COM4 the host sees, if a serial function is bound):"
ls -l /dev/ttyGS* 2>/dev/null || echo "  (no /dev/ttyGS* serial gadget)"
echo "gadget-related kernel messages:"
dmesg 2>/dev/null | grep -iE 'dwc2|gadget|g_ether|rndis|cdc|ecm|ncm|configfs' | tail -30 || echo "  (dmesg unavailable)"
echo "--- Bluetooth (tethering / pairing: 'forget device' = agent/pairing reject) ---"
systemctl status bluetooth --no-pager 2>/dev/null | head -6 || echo "  (no bluetooth service)"
echo "bt-agent (NoInputNoOutput pairing agent):"
systemctl status bt-agent --no-pager 2>/dev/null | head -6 || echo "  (no bt-agent service)"
echo "controller state (Powered/Discoverable/Pairable + registered agent):"
{ echo -e "show\nagent\ndefault-agent\nquit"; } | bluetoothctl 2>/dev/null | grep -iE 'Powered|Discoverable|Pairable|Alias|Agent|Controller' || echo "  (bluetoothctl unavailable)"
echo "paired devices:"
bluetoothctl devices Paired 2>/dev/null || bluetoothctl paired-devices 2>/dev/null || echo "  (none / unavailable)"
echo "recent bluetooth/bt-agent journal:"
journalctl -u bluetooth -u bt-agent --no-pager -n 20 2>/dev/null || echo "  (journal unavailable)"
echo "bt_tether config (needs [plugins.bt_tether] mac = your phone's BT MAC):"
grep -A6 'plugins.bt_tether' /etc/pwnghost/config.toml 2>/dev/null || echo "  (no [plugins.bt_tether] block)"
echo "--- Network ---"
ip addr
nmcli -f DEVICE,TYPE,STATE,CONNECTION device 2>/dev/null
echo "--- Listening ports ---"
ss -tlnp
echo "--- bettercap (capture backend) ---"
pgrep -a bettercap || echo "bettercap not running"
echo "--- Disk ---"
df -h
echo "=== End ==="

# Self-heal SSH if it's not actually listening -- cheap, safe: regenerate
# host keys (covers the "keys went missing/corrupted" case) and restart.
# Unlike oxigotchi's equivalent, there's no emergency-ssh fallback daemon
# to fall back to here (that's a separate, deliberate security tradeoff,
# not yet made for this project).
if ! ss -tln | grep -q ":22 "; then
    ssh-keygen -A
    systemctl restart ssh 2>/dev/null || systemctl restart sshd 2>/dev/null
    echo "SSH healed at $(date)"
fi
