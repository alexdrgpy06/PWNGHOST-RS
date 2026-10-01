#!/bin/bash -e
# 01-runtime-overlay/00-run.sh - Install the BT-PAN / USB-tether / zram /
# watchdog runtime overlay.
#
# Salvaged from oxigotchi/services/ (18 systemd units) and
# rpiproj/stage3/05-install-oxigotchi/files/ (the matching rootfs overlay
# tree), with identifiers renamed to their pwnghost-rs equivalents
# (oxigotchi.service -> pwnghost-rs.service, /etc/oxigotchi -> /etc/pwnghost,
# /var/tmp/pwnagotchi -> /var/tmp/pwnghost, etc.).
#
# USB gadget: this stage uses the plain g_ether kernel gadget -- the same
# configuration tools/rebase-jayofelony (the pipeline that actually ships)
# uses and the only one confirmed working on real hardware. The hand-rolled
# libcomposite RNDIS+ACM configfs gadget this stage used to install
# (usb-gadget-setup.sh + usb-gadget-setup.service) has been DELETED: it
# enumerated as "unknown device" on the real test machine, which is why
# tools/rebase-jayofelony/build.sh records that approach as abandoned, and
# leaving it here meant the two pipelines shipped contradictory gadgets.
# g_ether is now requested by files/etc/modules-load.d/pwnghost-usb-gadget.conf
# in this same overlay -- see that file for why it is needed on top of
# stage1/00-boot-files/files/cmdline.txt (which currently carries
# `modules-load=dwc2` WITHOUT `,g_ether`; stage1 is outside this stage, and
# correcting it there is still worth doing).

# Runtime directories the daemon / overlay scripts expect.
install -d -m 755 \
    "${ROOTFS_DIR}/var/lib/pwnghost/log" \
    "${ROOTFS_DIR}/var/lib/pwnghost/data"

# Copy the whole overlay (etc/, usr/, lib/) into the rootfs.
#
# --keep-dirlinks (-K) is required here: this bookworm rootfs is usrmerged
# (${ROOTFS_DIR}/lib is a symlink to usr/lib), but the overlay's own source
# tree has a real directory at files/lib/ (for
# lib/systemd/system-shutdown/safe-shutdown.sh). Without -K, rsync's
# default behavior when the source has a real directory where the
# destination has a symlink is to DELETE the destination symlink and
# create a real directory in its place -- which replaced the entire
# /lib -> usr/lib symlink with a new, nearly-empty directory containing
# only the one path this overlay ships, destroying access to everything
# else that used to live there (confirmed the hard way: this took out
# /lib/ld-linux-armhf.so.3, the armhf dynamic linker itself, breaking
# every subsequent qemu-emulated exec in the chroot). -K tells rsync to
# follow the existing symlink instead of replacing it.
rsync -a -K files/ "${ROOTFS_DIR}/"

# --- Explicit modes for everything the overlay just installed -------------
#
# NOTHING may rely on an inherited mode here. rsync from a Windows/NTFS
# checkout (and, in the sibling tools/rebase-jayofelony pipeline, through a
# Docker Desktop bind mount) carries no usable Unix permission bits at all:
# every overlay file is recorded in git as 100644, and the effective mode
# rsync ends up writing has been observed to be world-writable in practice.
# The rebase pipeline learned this the hard way -- a real boot logged
#   Configuration file /etc/systemd/system/bt-pan@.service is marked world-writable
# for exactly the units that had been left out of its explicit chmod list
# (see tools/rebase-jayofelony/build.sh, the chmod block in its overlay
# install step). systemd, udev and run-parts all execute these as root, so a
# world-writable copy is a local root privilege escalation, not log noise.
#
# Also note: `chmod +x` is NOT an acceptable substitute anywhere below. It
# ORs in the x bits and leaves g+w/o+w untouched, turning a 0666 file into
# 0777. Always set the absolute mode.

# Root-executed scripts: 0755.
chmod 0755 "${ROOTFS_DIR}/usr/local/bin/bootlog.sh" \
           "${ROOTFS_DIR}/usr/local/bin/buffer-cleaner.sh" \
           "${ROOTFS_DIR}/usr/local/bin/nm-watchdog.sh" \
           "${ROOTFS_DIR}/usr/local/bin/rsync-zram.sh" \
           "${ROOTFS_DIR}/usr/local/bin/safe-shutdown.sh" \
           "${ROOTFS_DIR}/usr/local/bin/usb-net-setup.sh" \
           "${ROOTFS_DIR}/usr/local/bin/wifi-country.sh" \
           "${ROOTFS_DIR}/usr/local/bin/zram-setup.sh" \
           "${ROOTFS_DIR}/usr/local/bin/zram-teardown.sh" \
           "${ROOTFS_DIR}/usr/local/bin/bt-pan-connect" \
           "${ROOTFS_DIR}/usr/local/bin/bt-pan-disconnect" \
           "${ROOTFS_DIR}/lib/systemd/system-shutdown/safe-shutdown.sh"
chown root:root "${ROOTFS_DIR}/usr/local/bin/bootlog.sh" \
                "${ROOTFS_DIR}/usr/local/bin/buffer-cleaner.sh" \
                "${ROOTFS_DIR}/usr/local/bin/nm-watchdog.sh" \
                "${ROOTFS_DIR}/usr/local/bin/rsync-zram.sh" \
                "${ROOTFS_DIR}/usr/local/bin/safe-shutdown.sh" \
                "${ROOTFS_DIR}/usr/local/bin/usb-net-setup.sh" \
                "${ROOTFS_DIR}/usr/local/bin/wifi-country.sh" \
                "${ROOTFS_DIR}/usr/local/bin/zram-setup.sh" \
                "${ROOTFS_DIR}/usr/local/bin/zram-teardown.sh" \
                "${ROOTFS_DIR}/usr/local/bin/bt-pan-connect" \
                "${ROOTFS_DIR}/usr/local/bin/bt-pan-disconnect" \
                "${ROOTFS_DIR}/lib/systemd/system-shutdown/safe-shutdown.sh"

# systemd units: 0644 root:root. Previously this script chmodded ZERO of
# them, so all fourteen shipped with whatever mode rsync produced. Named
# explicitly rather than via a *.service/*.timer glob, matching
# tools/rebase-jayofelony/build.sh -- a glob over the whole directory also
# matches pre-existing units, including dangling symlinks that make chmod
# fail and, under `bash -e`, abort the stage.
chmod 0644 "${ROOTFS_DIR}/etc/systemd/system/bootlog.service" \
           "${ROOTFS_DIR}/etc/systemd/system/bt-agent.service" \
           "${ROOTFS_DIR}/etc/systemd/system/bt-pan@.service" \
           "${ROOTFS_DIR}/etc/systemd/system/buffer-cleaner.service" \
           "${ROOTFS_DIR}/etc/systemd/system/buffer-cleaner.timer" \
           "${ROOTFS_DIR}/etc/systemd/system/nm-watchdog.service" \
           "${ROOTFS_DIR}/etc/systemd/system/rsync-zram.service" \
           "${ROOTFS_DIR}/etc/systemd/system/rsync-zram.timer" \
           "${ROOTFS_DIR}/etc/systemd/system/safe-shutdown.service" \
           "${ROOTFS_DIR}/etc/systemd/system/usb-net.service" \
           "${ROOTFS_DIR}/etc/systemd/system/wifi-country.service" \
           "${ROOTFS_DIR}/etc/systemd/system/zram-data.service" \
           "${ROOTFS_DIR}/etc/systemd/system/zram-log.service"
chown root:root "${ROOTFS_DIR}/etc/systemd/system/bootlog.service" \
                "${ROOTFS_DIR}/etc/systemd/system/bt-agent.service" \
                "${ROOTFS_DIR}/etc/systemd/system/bt-pan@.service" \
                "${ROOTFS_DIR}/etc/systemd/system/buffer-cleaner.service" \
                "${ROOTFS_DIR}/etc/systemd/system/buffer-cleaner.timer" \
                "${ROOTFS_DIR}/etc/systemd/system/nm-watchdog.service" \
                "${ROOTFS_DIR}/etc/systemd/system/rsync-zram.service" \
                "${ROOTFS_DIR}/etc/systemd/system/rsync-zram.timer" \
                "${ROOTFS_DIR}/etc/systemd/system/safe-shutdown.service" \
                "${ROOTFS_DIR}/etc/systemd/system/usb-net.service" \
                "${ROOTFS_DIR}/etc/systemd/system/wifi-country.service" \
                "${ROOTFS_DIR}/etc/systemd/system/zram-data.service" \
                "${ROOTFS_DIR}/etc/systemd/system/zram-log.service"

# Non-unit, non-script config files root parses. 99-bt-pan.conf feeds
# NetworkManager and pwnghost-usb-gadget.conf tells systemd-modules-load
# which kernel modules to insmod as root -- both are as good as executable
# from an attacker's point of view if they are writable.
chmod 0644 "${ROOTFS_DIR}/etc/NetworkManager/conf.d/99-bt-pan.conf" \
           "${ROOTFS_DIR}/etc/modules-load.d/pwnghost-usb-gadget.conf"
chown root:root "${ROOTFS_DIR}/etc/NetworkManager/conf.d/99-bt-pan.conf" \
                "${ROOTFS_DIR}/etc/modules-load.d/pwnghost-usb-gadget.conf"

# Parent directories: a world-writable directory lets an attacker replace a
# correctly-moded file inside it, so the file modes above are only as good
# as these.
chmod 0755 "${ROOTFS_DIR}/usr/local/bin" \
           "${ROOTFS_DIR}/etc/systemd/system" \
           "${ROOTFS_DIR}/etc/NetworkManager/conf.d" \
           "${ROOTFS_DIR}/etc/modules-load.d" \
           "${ROOTFS_DIR}/lib/systemd/system-shutdown"
chmod 0700 "${ROOTFS_DIR}/etc/NetworkManager/system-connections"

# NetworkManager silently ignores connection profiles that aren't mode 600
# owned by root -- rsync from a Windows/NTFS checkout carries no reliable
# Unix permission bits, so this must be set explicitly at build time.
chmod 600 "${ROOTFS_DIR}/etc/NetworkManager/system-connections/usb0.nmconnection"
chown root:root "${ROOTFS_DIR}/etc/NetworkManager/system-connections/usb0.nmconnection"

# Fail the stage if anything this overlay owns is still group- or
# other-writable. The chmod lists above are hand-maintained; nothing used to
# check them, which is exactly how all fourteen units shipped unmoded. Walk
# the overlay SOURCE tree so the check is scoped to files this stage owns
# and never gates the build on the base rootfs.
OVERLAY_MODE_VIOLATIONS=0
echo "01-runtime-overlay: installed file modes:"
while IFS= read -r src; do
    [ -n "${src}" ] || continue
    rel="${src#files/}"
    dst="${ROOTFS_DIR}/${rel}"
    [ -e "${dst}" ] || continue
    printf '  %-4s %-11s /%s\n' \
        "$(stat -c '%a' "${dst}")" "$(stat -c '%U:%G' "${dst}")" "${rel}"
    if [ -n "$(find "${dst}" -maxdepth 0 -perm /022)" ]; then
        echo "01-runtime-overlay: FATAL /${rel} is group/other-writable and root reads or executes it" >&2
        OVERLAY_MODE_VIOLATIONS=$((OVERLAY_MODE_VIOLATIONS + 1))
    fi
done <<OVERLAY_MODE_LIST
$(find files -type f | sort)
OVERLAY_MODE_LIST
if [ "${OVERLAY_MODE_VIOLATIONS}" -ne 0 ]; then
    echo "01-runtime-overlay: ${OVERLAY_MODE_VIOLATIONS} overlay file(s) left group/other-writable -- refusing to build a local root privilege escalation into the image. Add the missing path to the chmod lists above." >&2
    exit 1
fi

# logrotate for the on-zram logs.
install -d -m 755 "${ROOTFS_DIR}/etc/logrotate.d"
cat > "${ROOTFS_DIR}/etc/logrotate.d/pwnghost-rs" << 'EOF'
/var/log/pwnghost/*.log {
    daily
    rotate 7
    compress
    delaycompress
    missingok
    notifempty
    create 644 root root
}
EOF
# logrotate 3.18+ skips any config file that is group- or other-writable,
# which would silently stop rotation of the zram-backed logs. The heredoc
# above inherits root's umask; pin it rather than depend on that.
chmod 0644 "${ROOTFS_DIR}/etc/logrotate.d/pwnghost-rs"
chown root:root "${ROOTFS_DIR}/etc/logrotate.d/pwnghost-rs"

on_chroot << EOF
set +e
for unit in usb-net.service wifi-country.service zram-log.service \
            zram-data.service rsync-zram.timer buffer-cleaner.timer bt-agent.service \
            nm-watchdog.service safe-shutdown.service bootlog.service; do
    systemctl enable "\$unit" && echo "enabled \$unit" || echo "pwnghost-rs: could not enable \$unit (continuing)"
done
systemctl enable NetworkManager.service 2>/dev/null || true
systemctl enable ssh.service 2>/dev/null || systemctl enable sshd.service 2>/dev/null || true

# --- USB gadget serial console (ttyGS0): NOT enabled ----------------------
# This used to run `systemctl enable serial-getty@ttyGS0.service`, on the
# stated belief that g_ether composites a CDC ACM function alongside the
# Ethernet one. It does not: g_ether is RNDIS + CDC-ECM/CDC-Subset only,
# and there is no ACM function, so /dev/ttyGS0 never appears. The only
# thing that ever created a ttyGS0 on this image was the hand-rolled
# libcomposite gadget (acm.GS0 in the deleted usb-gadget-setup.sh) -- the
# same gadget that enumerated as "unknown device" on real hardware and that
# tools/rebase-jayofelony/build.sh records as abandoned. With that gone,
# enabling the getty would only add a unit that fails at every boot for a
# device node that cannot exist, so it stays disabled. If a USB serial
# console is genuinely wanted later, it needs a real gadget function
# (g_serial or g_multi), not a getty on a device nothing creates.

# bt-pan@.service is a template unit started per-device MAC at runtime
# (systemctl start bt-pan@AA:BB:CC:DD:EE:FF.service), not enabled here.

usermod -aG bluetooth ${FIRST_USER_NAME} 2>/dev/null || true
# Runtime state dirs are chowned to the first user so logs/captures are
# readable and manageable without sudo. /etc/pwnghost is deliberately NOT in
# this list any more: pwnghost-rs.service runs as root (no User= in
# stage5/00-install-pwnghost/00-run.sh), so it does not need the config dir
# to be user-owned, and handing an unprivileged account write access to the
# config file a root daemon parses is the same privilege escalation this
# stage now guards against for every other file it installs.
chown root:root /etc/pwnghost
chmod 0755 /etc/pwnghost
chown -R ${FIRST_USER_NAME}:${FIRST_USER_NAME} /var/log/pwnghost /var/tmp/pwnghost /var/lib/pwnghost
EOF

echo "runtime overlay installation complete"
