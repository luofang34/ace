# Cessna 172S Skyhawk SP N642SP Example

Real-aircraft vehicle definition for Cessna 172S Skyhawk SP registration **N642SP** (serial number `172S8050`).

## Data Provenance

- **POH & airframe limits**: Cessna 172S Information Manual `172SPHUS05` (original issue 8 July 1998, Rev. 5, 2004), normal-category MTOW 2,550 lb (`1156.66 kg`), 53 US gal usable fuel, Lycoming IO-360-L2A (`134.2 kW` at 2,700 rpm), and fixed-pitch McCauley `1A170E/JHA7660` propeller.
- **Weight & balance**: Blue Sky Aviation Association weighing record of 6 Feb 2026 (`1697.42 lb` basic empty weight at `FS 40.26` with unusable fuel and full oil).
- **Aerodynamic polar**: `Simulate` (`vehicles/c172/fdm/c172_class_reference.xml`) drag polar fitted to POH Figures 5-6 and 5-8 without wheel speed fairings, and `CLmax` fitted to POH Figure 5-3 stall speeds at `2,550 lb`.

## Running

```bash
cargo run --bin aex -- synthesize examples/n642sp/vehicle.json --format json
cargo run --bin aex -- payload-range examples/n642sp/vehicle.json \
  --distance mission.distance --remaining mission.remaining_fuel \
  --maximum-takeoff-mass weight.mtow --maximum-payload weight.maximum_payload \
  --format json
cargo run --bin aex -- export examples/n642sp/vehicle.json --output-dir .ace/n642sp-pkg --format json
```
