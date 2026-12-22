#!/bin/sh
# deb/rpm post-install and post-remove: pick up the udev rule. The service is NOT enabled
# (systemctl enable --now 8bitdo4linux).
udevadm control --reload 2>/dev/null || true
exit 0
