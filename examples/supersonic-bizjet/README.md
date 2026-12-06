# Mach 1.4 8-PAX Supersonic Business Jet (Raymer Ch. 5 Sizing & Trade Study)

This example synthesizes and optimizes a **Mach 1.4, 8-passenger, 4,200 nmi** supersonic business jet using coupled first-principles Raymer sizing:

1. **Geometry-coupled supersonic aerodynamics** (`aircraft.swept_wing_aero`): skin friction, Korn drag-divergence Mach, Sears-Haack/swept-wing wave drag, subsonic/supersonic induced drag `K`, and swept low-speed `CL_max`.
2. **Altitude/Mach-lapsed constraint diagram & auto-corner** (`aircraft.constraint_sizing`): takeoff field length, 14 CFR 25.121 twin OEI second-segment climb, landing field/stall wing-loading ceiling, and Mach 1.4 FL500 cruise with automatic minimum-thrust corner `(W/S*, T/W*)`.
3. **5-segment Breguet mission fuel** (`aircraft.breguet_mission_fuel`) & **Raymer Ch. 15 component weight buildup** (`aircraft.component_weight`), closed via `closures.sizing_loop` over `MTOW <-> wing/engine size <-> aero <-> fuel <-> OEW`.
4. **2D `(wing.sweep, wing.aspect_ratio)` trade study**: feasibility-masked MTOW landscape + Pareto pattern-search refinement + CFD calibration offsets (`aero.cfd_delta_*`).

## Quickstart

```bash
cargo run --bin aex -- synthesize examples/supersonic-bizjet/vehicle.json

cargo run --bin aex -- chart \
  examples/supersonic-bizjet/vehicle.json \
  sizing \
  --artifact /tmp/sbj-constraints.svg

cargo run --bin aex -- study \
  examples/supersonic-bizjet/vehicle.json \
  --plan examples/supersonic-bizjet/trade-study.json \
  --chart weight.mtow \
  --artifact /tmp/sbj-weight-landscape.svg \
  --output /tmp/sbj-study.json

cargo run --bin aex -- study \
  examples/supersonic-bizjet/vehicle.json \
  --plan examples/supersonic-bizjet/refine-study.json \
  --output /tmp/sbj-refine.json

cargo run --bin aex -- drawing \
  examples/supersonic-bizjet/vehicle.json \
  --directory /tmp/sbj-drawing \
  --paper A3
```
