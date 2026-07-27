#!/bin/bash
# pwnghost-usb-gadget.sh -- composite USB gadget built for Windows 11.
#
# The base image's `modules-load=dwc2,g_ether` gadget presents RNDIS, which
# Windows 11 refuses to auto-install a driver for (it shows up as an unknown
# device / a stray COM port and never becomes usb0). This replaces it with a
# libcomposite gadget exposing TWO functions:
#
#   * ncm.usb0  (CDC-NCM) -- Windows 10 1809+/11 bind their inbox usbncm.sys to
#     this automatically, so usb0 networking works with no manual driver step
#     (unlike RNDIS). macOS/Linux support NCM natively too.
#   * acm.GS0   (CDC-ACM) -- a serial console on /dev/ttyGS0. Windows binds
#     usbser.sys to this reliably, so even if NCM networking never comes up the
#     device still presents a real COMx login terminal (serial-getty@ttyGS0).
#     This is the guaranteed-working fallback for headless access on Windows.
#
# For `cmdline.txt` this pairs with `modules-load=dwc2` (g_ether removed by the
# build). Idempotent and non-fatal: any failure leaves the boot otherwise intact.
set -euo pipefail

GADGET=/sys/kernel/config/usb_gadget/pwnghost

modprobe libcomposite 2>/dev/null || true
# The function drivers are normally autoloaded when their configfs dirs are
# created, but load them explicitly so a missing autoload doesn't fail the
# gadget under `set -e`.
modprobe usb_f_ncm 2>/dev/null || true
modprobe usb_f_acm 2>/dev/null || true

# Already configured and bound? Nothing to do (service may be re-run).
if [ -e "$GADGET/UDC" ] && [ -n "$(cat "$GADGET/UDC" 2>/dev/null || true)" ]; then
    exit 0
fi

# A UDC (USB Device Controller) must exist -- i.e. dwc2 loaded in peripheral
# mode. If there is none, this board isn't in gadget mode; bail cleanly.
if [ -z "$(ls /sys/class/udc 2>/dev/null || true)" ]; then
    echo "pwnghost-usb-gadget: no UDC present (dwc2 not in peripheral mode); skipping" >&2
    exit 0
fi

mkdir -p "$GADGET"
cd "$GADGET"

echo 0x1d6b > idVendor          # Linux Foundation
echo 0x0104 > idProduct         # Multifunction Composite Gadget
echo 0x0100 > bcdDevice
echo 0x0200 > bcdUSB
# Composite (IAD) device class so Windows enumerates both functions.
echo 0xEF > bDeviceClass
echo 0x02 > bDeviceSubClass
echo 0x01 > bDeviceProtocol

mkdir -p strings/0x409
echo "pwnghost0001" > strings/0x409/serialnumber
echo "PWNGHOST-RS"  > strings/0x409/manufacturer
echo "PWNGHOST-RS USB Gadget" > strings/0x409/product

mkdir -p configs/c.1/strings/0x409
echo "NCM + serial console" > configs/c.1/strings/0x409/configuration
echo 250 > configs/c.1/MaxPower

# --- CDC-NCM (network) -----------------------------------------------------
mkdir -p functions/ncm.usb0
# Fixed, locally-administered MACs so the host doesn't treat every boot as a
# brand-new adapter (which would reset the host's static IP each time).
echo "42:63:66:67:68:69" > functions/ncm.usb0/dev_addr
echo "42:63:66:67:68:6a" > functions/ncm.usb0/host_addr

# --- CDC-ACM (serial console -> /dev/ttyGS0) -------------------------------
mkdir -p functions/acm.GS0

ln -sf functions/ncm.usb0 configs/c.1/
ln -sf functions/acm.GS0  configs/c.1/

# Bind to the first available USB Device Controller to activate the gadget.
ls /sys/class/udc | head -n1 > UDC
echo "pwnghost-usb-gadget: bound NCM + ACM gadget to $(cat UDC)"

# NOTE: do NOT call `systemctl restart serial-getty@ttyGS0` from here. This
# script runs as a systemd oneshot ExecStart, and a synchronous systemctl call
# back into systemd from inside a unit's own start job deadlocks -- it hung this
# service forever, and because the service was ordered before networking, the
# whole boot (networking -> network.target -> pwnghost-rs -> the e-ink display)
# stalled behind it. The getty is instead nudged asynchronously from the unit's
# ExecStartPost (systemctl --no-block), which cannot deadlock.
