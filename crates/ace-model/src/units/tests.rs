use super::*;

#[test]
fn dimensional_arithmetic_converts_and_rejects_inconsistent_operations() -> ModelResult<()> {
    let span = Quantity::new(35.0, Unit::Meter)?.dimensional()?;
    let area = Quantity::new(100.0, Unit::SquareMeter)?.dimensional()?;
    let ratio = span.power(2)?.multiply(area, true)?.to(Unit::Ratio)?;
    assert!((ratio.value - 12.25).abs() < 1e-12);
    assert!(span.add(area, false).is_err());
    assert!(Quantity::new(f64::NAN, Unit::Meter).is_err());
    assert_eq!(
        Quantity::new(1.0, Unit::NauticalMile)?
            .to(Unit::Meter)?
            .value,
        1852.0
    );
    assert!(
        Quantity::new(1.0, Unit::Dollar)?
            .to(Unit::Kilogram)
            .is_err()
    );
    Ok(())
}

#[test]
fn singular_and_overflowing_expressions_are_errors() -> ModelResult<()> {
    let one = Quantity::new(1.0, Unit::Ratio)?.dimensional()?;
    let zero = Quantity::new(0.0, Unit::Ratio)?.dimensional()?;
    assert!(one.multiply(zero, true).is_err());
    assert!(one.power(17).is_err());
    Ok(())
}

#[test]
fn power_specific_fuel_consumption_matches_shaft_work_dimensions() -> ModelResult<()> {
    let bsfc = Quantity::new(0.27, Unit::KilogramPerKilowattHour)?;
    assert!((bsfc.to(Unit::KilogramPerJoule)?.value - 0.27 / 3.6e6).abs() < 1e-20);
    let power = Quantity::new(100_000.0, Unit::Watt)?.dimensional()?;
    let flow = bsfc
        .dimensional()?
        .multiply(power, false)?
        .to(Unit::KilogramPerSecond)?;
    assert!((flow.value - 0.0075).abs() < 1e-15);
    assert!(bsfc.to(Unit::KilogramPerNewtonSecond).is_err());
    Ok(())
}

#[test]
fn thermal_transport_and_electrical_dimensions_compose_cleanly() -> ModelResult<()> {
    let k = Quantity::new(0.025, Unit::WattPerMeterKelvin)?.dimensional()?;
    let temp = Quantity::new(300.0, Unit::Kelvin)?.dimensional()?;
    let dist = Quantity::new(0.01, Unit::Meter)?.dimensional()?;
    let area = Quantity::new(2.0, Unit::SquareMeter)?.dimensional()?;
    let q_flux = k
        .multiply(temp, false)?
        .multiply(dist, true)?
        .to(Unit::WattPerSquareMeter)?;
    assert!((q_flux.value - 750.0).abs() < 1e-12);
    let power = q_flux
        .dimensional()?
        .multiply(area, false)?
        .to(Unit::Watt)?;
    assert!((power.value - 1500.0).abs() < 1e-12);

    let mu = Quantity::new(1.8e-5, Unit::PascalSecond)?.dimensional()?;
    let rho = Quantity::new(1.2, Unit::KilogramPerCubicMeter)?.dimensional()?;
    let nu = mu.multiply(rho, true)?.to(Unit::SquareMeterPerSecond)?;
    assert!((nu.value - 1.5e-5).abs() < 1e-15);

    let v = Quantity::new(28.0, Unit::Volt)?.dimensional()?;
    let a = Quantity::new(10.0, Unit::Ampere)?.dimensional()?;
    assert!((v.multiply(a, false)?.to(Unit::Watt)?.value - 280.0).abs() < 1e-12);
    assert!(Quantity::new(300.0, Unit::Kelvin)?.to(Unit::Ratio).is_err());
    for (text, unit) in [
        ("\"K\"", Unit::Kelvin),
        ("\"W/m^2\"", Unit::WattPerSquareMeter),
        ("\"Pa*s\"", Unit::PascalSecond),
        ("\"W/(m*K)\"", Unit::WattPerMeterKelvin),
    ] {
        let parsed: Unit =
            serde_json::from_str(text).map_err(|e| ModelError::invalid("u", e.to_string()))?;
        assert_eq!(parsed, unit);
        assert_eq!(
            serde_json::to_string(&unit).map_err(|e| ModelError::invalid("u", e.to_string()))?,
            text
        );
    }
    Ok(())
}
