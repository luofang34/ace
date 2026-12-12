use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use ace_engine::{Margin, Registry, Session, Snapshot, evaluate_requirements};
use ace_model::{Quantity, Source, Unit, VehicleModel};
use serde::Serialize;

use crate::domain::diagnostic::{AexError, AexResult};

mod aero;
mod aerothermal;
pub(crate) mod catalog;
mod component_weight;
mod flight;
mod geometry;
mod kernel;
mod mission_fuel;
mod performance;
mod rde_ascent;
mod rde_propulsion;
mod vspaero;
mod weight;

#[derive(Debug, Serialize)]
pub(crate) struct SynthesisReport {
    model: VehicleModel,
    completed: bool,
    assessment: ace_engine::Assessment,
    snapshot: Snapshot,
    margins: BTreeMap<String, Margin>,
}

pub(crate) fn run_blocking(
    path: &Path,
    overrides: &BTreeMap<String, String>,
) -> AexResult<SynthesisReport> {
    let mut session = open_blocking(path, overrides)?;
    let snapshot = session.run()?;
    let margins = evaluate_requirements(session.model(), &snapshot)?;
    Ok(SynthesisReport {
        model: session.model().clone(),
        completed: snapshot.complete(),
        assessment: ace_engine::assess(session.model(), &snapshot)?,
        snapshot,
        margins,
    })
}

pub(crate) fn open_blocking(
    path: &Path,
    overrides: &BTreeMap<String, String>,
) -> AexResult<Session> {
    let content = fs::read_to_string(path).map_err(|source| AexError::Read {
        path: path.into(),
        source,
    })?;
    let model: VehicleModel = serde_yaml::from_str(&content).map_err(|source| AexError::Yaml {
        path: path.into(),
        source,
    })?;
    create_session_blocking(model, overrides)
}

fn register_builtin_plugins(registry: &mut Registry) -> AexResult<()> {
    ace_physics::register(registry)?;
    registry.register(Arc::new(weight::WeightPlugin::new()))?;
    registry.register(Arc::new(performance::PerformanceEnvelope::new()))?;
    registry.register(Arc::new(performance::ConstraintDiagram::new()))?;
    registry.register(Arc::new(performance::ConstraintSizing::new()))?;
    registry.register(Arc::new(performance::OperatingPoint::new()))?;
    registry.register(Arc::new(performance::OperatingPoint::trimmed()))?;
    registry.register(Arc::new(aero::SweptWingAero::new()))?;
    registry.register(Arc::new(component_weight::ComponentWeight::new()))?;
    registry.register(Arc::new(mission_fuel::BreguetMissionFuel::new()))?;
    registry.register(Arc::new(aerothermal::SphereForebody::new()))?;
    registry.register(Arc::new(rde_propulsion::RdeRbccPropulsion::new()))?;
    registry.register(Arc::new(rde_ascent::RdeSpaceplaneAscent::new()))?;
    for phase in flight_phases() {
        registry.register(Arc::new(phase))?;
    }
    Ok(())
}

pub(crate) fn create_session_blocking(
    model: VehicleModel,
    overrides: &BTreeMap<String, String>,
) -> AexResult<Session> {
    let mut registry = Registry::default();
    register_builtin_plugins(&mut registry)?;
    geometry::register_blocking(&model, &mut registry)?;
    vspaero::register_blocking(&model, &mut registry)?;
    kernel::register_blocking(&model, &mut registry)?;
    let mut session = Session::new(model, registry)?;
    let updates = parse_updates(overrides)?;
    session.edit(
        &updates,
        Source {
            kind: "user".into(),
            reference: "CLI override".into(),
            revision: None,
        },
    )?;
    Ok(session)
}

/// Sorted identifiers of every built-in synthesis plugin registered without a
/// vehicle-specific backend.
pub(crate) fn registered_plugin_ids() -> AexResult<Vec<String>> {
    let mut registry = Registry::default();
    register_builtin_plugins(&mut registry)?;
    let mut ids: Vec<String> = registry
        .iter()
        .map(|plugin| plugin.spec().identity.id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// Every state-driven flight-phase adapter a synthesis session registers.
fn flight_phases() -> Vec<flight::FlightPhase> {
    use flight::{FlightPhase, PhaseKind};
    let mut phases = vec![FlightPhase::with_kind(PhaseKind::GroundEstimate)];
    for kind in [
        PhaseKind::Level,
        PhaseKind::RouteCruise,
        PhaseKind::EnergyPath,
    ] {
        phases.extend([
            FlightPhase::with_kind(kind),
            FlightPhase::with_vspaero(kind),
            FlightPhase::with_kind(kind).propeller(),
            FlightPhase::with_kind(kind).propeller().vspaero(),
            FlightPhase::with_kind(kind).deck(),
            FlightPhase::with_kind(kind).deck().vspaero(),
        ]);
    }
    phases
}

/// Registered flight-phase adapter identifiers, as advertised by the capability manifest.
pub(crate) fn flight_phase_ids() -> Vec<String> {
    use ace_engine::AnalysisPlugin;
    flight_phases()
        .iter()
        .map(|phase| phase.spec().identity.id.clone())
        .collect()
}

/// Parse `name = "value unit"` assignments into checked quantities.
pub(crate) fn parse_updates(
    assignments: &BTreeMap<String, String>,
) -> AexResult<BTreeMap<String, Quantity>> {
    assignments
        .iter()
        .map(|(name, value)| Ok((name.clone(), parse_quantity(name, value)?)))
        .collect()
}

fn parse_quantity(name: &str, raw: &str) -> AexResult<Quantity> {
    let (value, unit) = raw.split_once(char::is_whitespace).ok_or_else(|| {
        AexError::validation(
            "AMBIGUOUS_UNITLESS_VALUE",
            name,
            "use an explicit quantity such as 37 m",
        )
    })?;
    let value = value
        .parse::<f64>()
        .map_err(|source| AexError::validation("INVALID_QUANTITY", name, source.to_string()))?;
    let unit: Unit = serde_json::from_value(serde_json::Value::String(unit.trim().into()))
        .map_err(|source| {
            AexError::validation("INVALID_QUANTITY_UNIT", name, source.to_string())
        })?;
    Quantity::new(value, unit).map_err(|source| AexError::Synthesis {
        source: source.into(),
    })
}

#[cfg(test)]
#[path = "synthesis/transaction/tests.rs"]
mod transaction_tests;
