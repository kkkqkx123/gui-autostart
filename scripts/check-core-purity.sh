#!/usr/bin/env bash
# Verify that the autostart core stays free of UI-framework dependencies.
#
# The host-portable core design (docs/plan/autostart-host-portable-core-design.md)
# forbids `autostart-core` from depending on any UI framework; host-specific
# code lives in `crates/host-gpui` (and future host adapters) and the
# application layer. This check resolves the core's normal dependency tree and
# fails when a UI framework crate shows up anywhere.
#
# Usage: scripts/check-core-purity.sh   (run from the autostart workspace root)

set -euo pipefail

# Crate names whose presence anywhere in the core dependency tree breaks the
# framework-agnostic seam. `--prefix depth` emits "depth name version (path)";
# awk picks the package-name field so source paths never take part in the match.
if hits=$(cargo tree -e normal --prefix depth -p autostart-core 2>&1 | awk '{print $2}' | grep -Ei '^(gpui|cpui|egui|eframe|epaint|emath|ecolor|tao|winit|slint|tauri)([-_]|$)'); then
    echo "FAIL: 'autostart-core' depends on a UI framework:"
    echo "$hits" | sed 's/^/    /'
    exit 1
else
    echo "ok: autostart-core"
fi

echo
echo "autostart-core is UI-framework free."
