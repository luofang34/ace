# Architecture decisions

Status: accepted for the Rust MVP.

## Project requirements

ACE's long-term goals are a fully free-software engineering workflow, advanced
design, and leading performance on representative supported workloads. The
complete workflow must be buildable, runnable, modifiable, and redistributable
using free software, including geometry, meshing, solvers, optimization,
visualization, and their toolchains and transitive dependencies. Required data
must permit the same workflow. Source availability or zero price alone does
not satisfy this requirement; essential capabilities must not depend on
restricted software or proprietary services.

Architecture must preserve replaceable solvers, explicit physical validity,
typed interfaces, reproducible evidence, and hardware portability. Algorithm
selection, incremental reuse, data layout, and parallel execution are evaluated
against actual workloads. Mature free software is reused where suitable;
custom numerical implementations require a demonstrated capability or
performance need and independent validation.

Performance claims require reproducible comparisons with relevant leading
implementations at matched physical models, accuracy, convergence criteria,
hardware, and workloads. Measurements include time to a validated solution,
memory use, and parallel scaling, with cache conditions stated explicitly.
Reduced accuracy or omitted physics must not be presented as an equivalent
solver speedup.

## ADR-001 — Deterministic core with thin adapters

All equations, root solves, mission integration, and chart data generation live
below the domain/model/service boundary. CLI and MCP handlers parse requests
and invoke the same `ApplicationService`; neither adapter invents performance
values.

## ADR-002 — Rust implementation

The independent implementation targets current stable Rust and forbids unsafe code.
Serde provides interface schemas, `uom` normalizes physical quantities,
Plotters renders SVG, and the official `rmcp` SDK serves MCP over stdio.

## ADR-003 — SI storage, explicit interface units

Core values use kg, N, m, m², m/s, W, Pa, kg/s, and seconds. Dimensional
inputs require a unit string. Outputs retain SI values with display metadata.
Scenario output uses the adjacent project's `default_unit_system`, with an
explicit interface override taking precedence and SI as the fallback when no
project exists. `aviation_us` displays speeds in kt, ordinary lengths and
altitudes in ft, masses in lb, and semantic distances in nmi. Presentation
conversion occurs after persistence, so content hashes and evidence identities
cover canonical SI values only.

## ADR-004 — Provenance and diagnostics are data

Resolved scalar inputs become assumption-ledger rows with source, confidence,
explicit/profile/default flags, and units. Every warning has a stable code,
severity, path, message, and context object. Strict mode promotes model
extrapolation, agent-assumption, and atypical-profile warnings to failures.
One typed registry owns the wire vocabulary and every explicit promotion
decision; CLI and MCP adapters invoke the same enforcement function.

## ADR-005 — Immutable content-addressed runs

Analyses write through an injected run repository. A completed directory is
never modified. The manifest identifies software, models, seed, artifacts, and
a SHA-256 hash over normalized content.

## ADR-006 — Explicit fidelity and validity

Every numerical result identifies model ID, version, fidelity level, and
validity status. Implemented models are fidelity 0 or 1. Approximations and
extrapolation remain visible regardless of numeric precision.
Resolution intersects every model domain with the declarations that model
consumes. Unsupported conditions are aggregated deterministically before
simulation, so validation and analysis share one rejection boundary.

## ADR-007 — Registered code, data-only profiles

Aircraft select known deterministic model IDs. Engine and propeller profiles
are YAML data loaded through an injected repository; profiles cannot execute
code. Tabulated propulsion profiles derive their validity bounds from their
data axes; an author-supplied prose or limit field cannot widen that support.

## ADR-008 — Separate aircraft, mission, requirements, and scenario

Scenario resolution combines independent versioned documents. Dotted-path
overrides apply before normalization, allowing reuse.
Wing area, span, and aspect ratio reconcile at this boundary: any two define
the third, rounded triples have a 0.5% tolerance, and the canonical ratio is
always recomputed from resolved area and span.

## ADR-009 — Segment-based mission

The quasi-steady solver supports taxi/fixed-time, takeoff, legacy climb,
energy climb/acceleration, cruise, loiter/reserve, descent, landing, and
fixed-fuel segments. Energy climb integrates specific-energy changes along an
ordered altitude/speed schedule with deterministic midpoint steps and current
mass. Each segment records start/end mass, fuel, distance, duration, altitude,
and warnings.

## ADR-010 — Parabolic baseline aerodynamics

The baseline is `CD = CD0 + k CL² + CDadditional + CDwave`, with
`k = 1/(πeAR)`. The optional power-law wave-drag term is labeled approximate
and warns in transonic use.

## ADR-011 — Power and thrust propulsion capabilities

Piston-propeller profiles expose shaft/propulsive power, bounded low-speed
thrust, and BSFC fuel flow. Turbofans expose altitude/Mach-lapsed thrust and
TSFC fuel flow. Shared performance code consumes either capability.

## ADR-012 — Explicit requirement semantics

Requirements use hard, soft, or report-only severity with `ge`, `le`, or `eq`
operators. Evaluations include actual/required quantities, pass state, absolute
and percentage margin, and tolerance warning state.

## ADR-013 — Serializable chart specifications

Analyses return renderer-independent axes, series, annotations, and warnings.
The SVG renderer consumes only this specification and never performs aircraft
calculations.

## ADR-014 — Declarative deterministic grids

Vehicle study grids take explicit samples or endpoint-inclusive linear or
logarithmic ranges per declared design variable and expand into a stable
Cartesian order. Candidates share unaffected calculations through the session
rather than a separate sweep cache.

## ADR-015 — Bounded scalar closure

Weight closure and envelope intersections require a sign-changing bracket and
use bounded iteration. Missing brackets and non-convergence are typed failures
with no silent clamping.

## ADR-016 — Calibration examples, not digital twins

The C172-class and B777-300ER-class examples demonstrate different scale and
propulsion modes. Broad acceptance bands test software behavior; no result
claims handbook, manufacturer, operational, or certification authority.

## ADR-017 — Backend-neutral geometry and analysis

Geometry generation and low-order analysis implement separate backend traits.
The native backend is always registered. Optional adapters consume resolved
canonical scenarios and return backend-neutral geometry, scalar, polar,
stability, provenance, unit, and warning structures. Adapter-specific
parameter identifiers remain private implementation details.

## ADR-018 — OpenVSP is an explicit subprocess refinement

OpenVSP runs through its headless script executable and produces `.vsp3`,
CompGeom wetted-area, and VSPAERO polar data. Native feasibility remains a
separate baseline in the response. Requesting OpenVSP is explicit, and any
launch, analysis, protocol, or parsing failure fails the request rather than
silently returning a native substitute.

The `.vsp3` model retains the complete generated airframe and propulsion
envelopes. CompGeom evaluates that full model, while VSPAERO consumes a named
set containing only lifting surfaces. Profile dimensions take precedence for
engine envelopes; otherwise dry-mass cube-root correlations provide
adapter-internal visual dimensions.

## ADR-019 — Editable designs use validated scenario overlays

An editable design is a normal scenario directory plus a persisted
backend-neutral `overrides` map. Creating a design copies its canonical
aircraft, mission, requirements, and profiles. Updating parameters validates
the prospective resolved scenario before atomically replacing the overlay.

## ADR-020 — Automatic refinement is bounded and independently verified

Automatic refinement uses deterministic coordinate search over canonical wing
area, aspect ratio, propulsion sizing, and fuel capacity. Wing span preserves
the planform identity, and propulsion growth carries an empty-mass penalty.
Convergence requires all requirements, mission power reserve, tail-volume,
aspect-ratio, and wing-spar packaging screens to pass. Optional OpenVSP runs
only on the selected candidate; its static-pitch result is an independent
verification gate and is not substituted into native feasibility.

## ADR-021 — Studies are shareable schema documents

A study is a schema-version-1 document that declares its baseline, variables,
derived parameters, objectives, constraints, selected snapshots, analysis
policy, and search policy. A baseline is either a relative scenario reference
or a complete embedded document set. Absolute references are rejected so the
same study can be copied, archived, and validated outside its authoring
directory.

Defaults are serialized and deterministic. Variable and objective identities
are stable, integer values are type checked, conditional variables reference
declared variables, and paths are canonical scenario paths. Search execution
is a service concern; the document remains useful without running a search.

## ADR-022 — Evaluations are immutable content-addressed evidence

A candidate identity is the SHA-256 digest of its schema version, baseline
digest, and normalized parameter map. An evaluation identity includes its
candidate and input identity, analysis method and model versions, fidelity,
status, metrics, constraints, diagnostics, provenance, dependencies, and
artifacts. Any result or provenance change therefore creates a new evaluation
rather than rewriting history.

File repositories persist evaluations and study archives as immutable,
digest-sharded JSON records. Repeating the same write is idempotent. Malformed
JSON and content-ID mismatches retain the stored path in a typed error.
Archives reference evaluation IDs and compact candidate descriptors; they do
not create mutable candidate directories.

## ADR-023 — Aircraft configurations use components and relationships

The canonical aircraft model represents configurations as stable component
instances and explicit relationships rather than deriving topology from one
configuration label. Components have identifiers, registered kinds, optional
reusable definitions, counts, data parameters, and analysis roles.
Relationships describe attachment, symmetry, repetition, alignment,
parallelism, continuity, and load-path intent. Backend-native geometry
identifiers, meshes, and solver entities do not enter this graph.

Missing topology in a schema-version-1 aircraft resolves to a versioned graph
inferred from the legacy configuration, engine count, and propeller presence.
Explicit topology takes precedence. Each backend advertises the component and
relationship kinds it supports. A canonical but unsupported graph returns an
explicit unsupported result; adapters do not flatten, drop, or reinterpret
components silently.

Backend support covers both vocabulary and graph shape. Component definitions
and roles are descriptive metadata, while counts, parameters, and relationship
endpoints must be consumed or rejected. Native conventional analysis requires
one fuselage, wing, horizontal tail, and vertical tail, and propulsion counts
must agree with the resolved propulsion model. OpenVSP advertises only the
component and relationship mappings implemented by its geometry adapter,
including conventional propellers and one- or two-engine envelopes. A
relationship outside a refinement backend's disciplines may be declared as
delegated only when the mandatory native baseline consumes it. OpenVSP
delegates `carries_load_to` and does not claim structural-load-path fidelity.

## ADR-024 — Refinement is a discipline-aware analysis graph

Geometry, aerodynamics, propulsion, structures, mission, controls, signatures,
and other disciplines are independent capabilities. Backend descriptors name
their disciplines, fidelity levels, and topology support. A refinement result
remains separate from native feasibility and never overwrites its provenance
or verdict.

Multi-fidelity policies decide which candidates advance to expensive analyses.
A failed, unavailable, unsupported, or out-of-validity refinement remains a
distinct state and does not cause silent substitution by a lower-fidelity
value. Solver decks, meshes, and detailed model files are artifacts rather
than canonical aircraft state.

## ADR-025 — Study archives preserve decisions without mutable workspaces

A study archive identifies the study and baseline digests, evaluator
signature, completion state, candidate descriptors, evaluation IDs, and
selected candidate IDs. It also records the optimizer generation, random state,
population, candidate outcomes, scores, and feasible Pareto set. Its content
identity covers every field. Selected candidate snapshots may also travel with
a study document, but immutable evaluation records remain separately
addressable evidence.

Archives record what was evaluated and selected without treating generated
candidate directories as durable state. Workflow tools may reconstruct a
candidate from the baseline and its parameter map, and promotion writes only
explicit user-selected canonical documents. Grid traversal follows declared
variable and value order. Evolutionary traversal is seeded, checkpoints its
random state after every population-construction step, and resumes from the
furthest matching immutable archive. Feasible-first ranking prevents a hard-infeasible candidate from
winning through objective score alone. Conditional combinations count toward
the evaluation limit only after they resolve to a unique descriptor.
Mass-closure derivations apply propulsion dry-mass changes to operating empty
mass and maximum takeoff mass together; fuel-capacity changes affect maximum
takeoff mass without altering operating empty mass.

Study IDs are human-stable names rather than revision identities. Retrieval
uses an archive ID when more than one study, baseline, or evaluator signature
shares a study ID. Promotion resolves the exact signature of the supplied
study document. Archive consumers verify candidate, evaluation, study, and
feasibility links before returning evidence or creating a design.

## ADR-026 — Solver boundaries are not physical roots

Bounded performance solves return a numeric value together with per-metric
validity. Interior roots are valid unless their operating condition requires
model extrapolation. Saturation at an atmosphere or default search boundary is
boundary-limited. A declared aircraft operating limit is an intentional
physical input and remains a valid limiting value.

Requirement evaluation is tri-state. A boundary-limited actual produces an
indeterminate result, with `passed: null` for compatibility, regardless of its
numeric margin. Hard indeterminate requirements and study constraints cannot
satisfy feasibility or enter a feasible Pareto set; evidence assigns them a
positive normalized violation. Extrapolated interior values remain distinct
from boundary-limited values so policy can treat them separately.

## ADR-027 — Declared cruise inputs do not prove achieved performance

Cruise declarations describe requested mission operating points. Each cruise
segment is evaluated at installed full capability, declared altitude and speed,
and simulated start mass when available. The segment with minimum excess power
defines aggregate achieved Mach and true airspeed. If that condition has no
level-flight solution, or if any declared condition cannot be evaluated,
aggregate achieved Mach, true airspeed, and minimum excess power are
unavailable rather than copied from another segment. Every supported declared
condition remains in the result, and all segments must close for cruise
feasibility. Aircraft operating altitude, Mach, and speed limits remain hard
condition gates. Unsupported or out-of-limit operating points remain explicit
and cannot produce a feasible native verdict.

Requirements bind only to achieved cruise metrics. The declared compatibility
field remains available for reporting, while legacy declared requirement paths
return `DECLARED_METRIC_NOT_BINDABLE` with the achieved replacement. This keeps
schema version 1 readable without allowing an input to prove its own
requirement.

## ADR-028 — Resolved aircraft geometry is the shared source of truth

Schema-version-1 aircraft may add optional fuselage length/diameter and
horizontal/vertical tail area/arm blocks. Resolution occurs per scalar:
explicit document values take precedence, while missing values on matching
conventional topology components use a named, versioned statistical
correlation. Each resolved value retains its unit and provenance.

Topology governs whether a geometry block may exist. Explicit geometry without
the corresponding component is invalid, and absent tailless components do not
receive conventional correlations. Native wetted area, structural tail-volume
screening, and OpenVSP generation consume the same resolved geometry so no
backend independently invents competing dimensions.

## ADR-029 — Mass properties close before stability is evaluated

The resolved aircraft contains one longitudinal mass statement spanning every
topology component. Explicit component masses take precedence. A selected
engine profile supplies installed engine dry mass when the matching component
does not declare a fixed mass. The remaining operating-empty-mass residual is
distributed only among statistical components with a named, versioned
correlation. Statistical weights vary by aircraft category and topology
component count before normalization. Fixed and profile masses are never
rescaled; if they exceed declared operating empty mass, resolution fails.

Every component mass and station records its source. Fuel and payload have
separate centroid stations. Native mission states combine the fixed
operating-empty moment with the simulated fuel and payload remaining after
each segment, so CG excursion follows the same histories used for mission mass
and fuel results. Missing tailless stations scale from resolved wing geometry
rather than a fixed dimensional placeholder. Immutable study evidence retains
the full typed mass statement, mission states, provenance, and failed
constraints. Evidence validation rechecks component/OEW closure, state mass
and moment closure, near-zero closure error, reported extrema, stability
support, every margin from neutral point/CG/reference chord, the instability
failure label, and provenance before assigning a content identity.

Conventional static margin uses a conceptual neutral point derived from the
resolved wing and horizontal-tail volume. Minimum and maximum CG and static
margin are bindable requirements. A nonpositive native static margin fails the
conceptual screen. Tailless topology retains mass and CG results, but its
neutral point is explicitly unsupported; static-margin requirements and study
objectives are therefore unavailable rather than numeric passes.

## ADR-030 — Trade surfaces are explicit row-major evidence

Chart specifications may add a surface whose scalar values and feasibility
mask use y-row/x-column order over the chart axes. The surface declares its
quantity label, unit, and contour levels. Shape, finite values, and strictly
increasing axes are validated before an artifact path is created. Existing
line, bar, and scatter specifications omit the additive field.

Constraint carpet plots consume the native constraint result rather than
recomputing aircraft physics in the renderer. Boundary series remain the exact
analyzer curves, while each surface cell records loading margin and feasibility
against the analyzer stall limit. Complete two-variable vehicle study grids use
the same representation. Evolutionary,
higher-dimensional, conditional, or incomplete study spaces remain Pareto
scatter and carry `IRREGULAR_TRADE_SPACE`; the chart layer never invents
missing grid cells.

## ADR-031 — OpenVSP is an accepted interim kernel behind an interchange boundary

OpenVSP is distributed under the NASA Open Source Agreement 1.3, which the Free
Software Foundation does not classify as free software. Until a free geometry
kernel reproduces its products, OpenVSP is an accepted, explicitly bounded
exception to the free-software project requirement for outer-mold-line
surfaces, intersected surface measurement, and CAD/mesh interchange export.

The boundary keeps the kernel replaceable. Canonical vehicle state never stores
kernel identifiers, parameters, or files. `vehicle.openvsp_geometry` consumes
only canonical `shape` bindings and composed placement frames, verifies the
kernel's parameter readback against the request, and publishes open interchange
artifacts: the canonicalized `.vsp3`, STEP AP203 surfaces, and a Wavefront OBJ
tessellation, each content-addressed with the kernel binary identity. Kernel
random identifiers and export time stamps are normalized so identical canonical
inputs reproduce identical digests, as ADR-022 requires. A replacement kernel
satisfies this decision when it publishes the same artifact schemas from the
same canonical inputs and its exported extents agree with the native concept
geometry within the adapter's verification tolerance.

## ADR-032 — Declared uncertainty is propagated by seeded sampling

Input uncertainty is design data, and a requirement may state the probability
with which it must hold. Uncertainty studies draw every uncertain independent
input jointly from a hand-written SplitMix64 generator whose algorithm, seed,
transforms and truncation rule are part of the content-addressed record, so a
plan reproduces its evidence byte for byte across platforms and dependency
updates. Computed outputs cannot be perturbed. Each draw runs the full
authoritative graph; no surrogate or reduced model is substituted.

A finite sample cannot prove a probability. Each requirement therefore reports
a Wilson 95% interval and a tri-state verdict against its declared confidence,
consistent with ADR-026. Missing evidence counts against satisfaction rather
than being discarded. Sampled feasibility is never `satisfied`: it is at best
provisional, and it stays unknown while any hard requirement lacks a declared
confidence or remains indeterminate.

## ADR-033 — Measured data recalibrates inputs, never outputs

Measurements are first-class evidence that can overturn a prediction. A
calibration case names its measured article, citation and assumptions, the
input values that reproduce the test conditions, and the bounded independent
inputs allowed to explain the observations. Computed outputs are never
overwritten by measured values, so every downstream result still flows through
the authoritative graph.

The fit records agreement before and after, the degrees of freedom and whether
every posterior residual lies within three measurement standard deviations. A
measurement the model cannot reach inside the declared bounds is reported as
inconsistent: that is evidence the model form or its bounds are wrong, not a
value to force. Applying the result is an explicit edit whose source is
`calibrated` and whose reference is the content-addressed record, so later
evidence traces back to the measurement that changed it. A calibration is local
to its article and conditions and does not qualify the model elsewhere.

## ADR-034 — Production cost is a graph output of the bill of materials

Cost at rate is a design objective, not an accounting afterthought. The
vehicle's production bill references the same mass items that drive mass
properties, so a structural change propagates to unit cost through ordinary
invalidation. Materials, processes and bought-in components are catalog data
with explicit units; learning rates, tooling and labor rates are declared per
process rather than hidden in a correlation.

The native estimator is conceptual: Wright learning at a constant burdened
rate and tooling amortized over the declared quantity. Its results are
approximate, its assumptions travel in the solver contract, and quantities or
catalog values outside its domain fail rather than extrapolate. Catalog
choices are typed transactions: a part's material or process can be swapped,
or the whole bill replaced, so variant matrices and interactive editing explore
discrete manufacturing options through the same validated path as geometry.

## ADR-035 — Systems of vehicles are judged by mission effectiveness per dollar

The unit of comparison above the vehicle is a force structure performing a
mission, not a single airframe closing its design point. A vehicle enters the
system layer only as a content-addressed capability record read from an exact
synthesis snapshot through an explicit parameter map, normally declared by
the vehicle model itself, so every fleet-level number traces back to the model revision, build and calculations behind it.
Autonomy, sensors and compute enter as vehicle parameters behind that record;
mission software is not modelled.

Campaigns are seeded, conceptual simulations with their model identity in the
record. All fleets share one environment stream, so differences come from the
fleets rather than from luck. Success is a hard threshold judged by a
tri-state verdict on a 95% interval over replications, consistent with
ADR-026. Cost effectiveness ranks only fleets that pass; a ratio is never
allowed to buy back a failed mission. Loss rates, prices and environment
probabilities are inputs whose provenance is the user's responsibility, and
outcomes are never better than the evidence behind their capabilities.

## ADR-036 — Reusable solver data lives in the vehicle catalog

Engine, propeller and similar profiles are reusable, versioned data, but a
vehicle file must stay self-contained so its calculations can be replayed. The
vehicle model therefore carries a catalog of typed entries (`kind`, `version`,
source and a kind-specific document). An analysis selects entries explicitly;
the selected entries enter its resources and thus its calculation evidence and
invalidation, exactly like missions or the production bill. The model only
checks the envelope; each solver validates the document kinds it reads and
rejects shapes it does not support. Catalog entries are edited through typed
transactions, so swapping an engine profile is an ordinary validated change.
