# Settings > Power's root helpers (Rust)

The root helpers behind Settings > Power: their commands, arguments, JSON, settings and state files, exit codes, log lines
and safety rules.

| Helper | Installed as | For |
| --- | --- | --- |
| `tune` | `/usr/lib/yggdrasil/tune` | processor multipliers, power limits and turbo, graphics card clocks, with the crash guard |
| `casefan` | `/usr/lib/yggdrasil/casefan` | the Corsair Commander Pro's fans and pump (Power > Cooling) |
| `gpufan` | `/usr/lib/yggdrasil/gpufan` | the NVIDIA card's fans |
| `powerlimit` | `/usr/lib/yggdrasil/powerlimit` | each power mode's processor speed cap and graphics card watts |
| `power` | `/usr/lib/yggdrasil/power` | the root service yggdrasil-power: the loops of the four in one process, the NVIDIA library loaded once |

The details (the units, the switches, each part's safety, upgrading, going back) are in
[docs/APPS_SETTINGS.md](../../docs/APPS_SETTINGS.md). `--dry-run` on every command prints each write instead of making it;
with `--root DIR` it runs against a fake tree with a stand-in card (`DIR/nvml.json`), and `--steps N` runs N rounds of a
loop on a virtual clock.

## Tests

`cargo test`: tune, casefan, gpufan, powerlimit and the power hold on fake seams (fake hwmon trees, a fake card, stand-in
MSRs), plus the merged service's rules.


