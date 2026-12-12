# RDE-RBCC Aerospace Plane (Mach 0–8 LH2/LOX)

Conceptual design, coupled CFD calibration, and verified `syspack` export example for a two-pod Rotating Detonation Engine Rocket-Based Combined-Cycle (RDE-RBCC) aerospace plane.

## Models & Plugins

- `propulsion.rde_rbcc` (`src/services/synthesis/rde_propulsion.rs`): evaluates ISA 1976 atmosphere + `mbd-systems::propulsion::evaluate_rde_rbcc_point` (NASA-7 chemistry, Kaemming–Paxson EAP pressure gain, Waltrup–Billig isolator unstart margin, SERN afterbody expansion, and LH2 regenerative wall cooling).
- `mission.rde_spaceplane_ascent` (`src/services/synthesis/rde_ascent.rs`): integrates Ejector RDE ($M=0..1.8$) -> Airbreathing RDE ($M=1.8..6.5$) -> Closed Rocket RDE ascent propellant closure (`LH2` / `LOX`), isolator envelope margin, and jacket thermal capacity.
- `RdeCfdCalibration` (`src/models/rde_calibration.rs`): assimilates native `ace-cfd` 2D/3D reactive detonation & coupled inlet–isolator diagnostics (`eap_gain_coeff`, `wall_stanton`, `isolator_unstart_factor`) back into synthesis overrides.
- `ace_export::compile_rde_spaceplane_to_syspack`: exports a `VerifiedSyspack` (`SystemKind::Spaceplane`) with cryogenic tanks, `RdeRbccRecord`, thermal cooling nodes/links, and TPS shield.

## Quick Commands

```bash
cargo run -- synthesize examples/rde-spaceplane/vehicle.json --format json
cargo run -- study examples/rde-spaceplane/vehicle.json examples/rde-spaceplane/trade-study.json --format json
```
