use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug)]
pub(super) enum Command {
    Capabilities {
        output: OutputArgs,
    },
    Validate {
        path: PathBuf,
        output: OutputArgs,
    },
    Resolve {
        scenario: PathBuf,
        common: CommonArgs,
    },
    Analyze {
        analysis: AnalyzeCommand,
    },
    Compare(CompareArgs),
    PayloadRange(PayloadRangeArgs),
    Catalog {
        vehicle: PathBuf,
        entry: Option<String>,
        output: OutputArgs,
    },
    Chart {
        vehicle: PathBuf,
        analysis: String,
        artifact: Option<PathBuf>,
        common: CommonArgs,
    },
    Profile {
        profile: ProfileCommand,
    },
    Plot(PlotArgs),
    Report(ReportArgs),
    Synthesize(ScenarioArgs),
    Export {
        scenario: PathBuf,
        output_dir: PathBuf,
        common: CommonArgs,
    },
    CfdRoute {
        problem: PathBuf,
        bundle_dir: Option<PathBuf>,
        run_native: bool,
        output: OutputArgs,
    },
    Drawing(DrawingArgs),
    Study {
        scenario: PathBuf,
        plan: PathBuf,
        chart: Option<String>,
        artifact: Option<PathBuf>,
        common: CommonArgs,
    },
    Edit {
        scenario: PathBuf,
        edits: Option<PathBuf>,
        from_feedback: Option<PathBuf>,
        expected_revision: Option<u64>,
        save_as: Option<PathBuf>,
        common: CommonArgs,
    },
    Promote {
        archive: PathBuf,
        candidate: String,
        save_as: PathBuf,
        output: OutputArgs,
    },
    Explain {
        scenario: PathBuf,
        parameter: String,
        depth: u32,
        common: CommonArgs,
    },
    Uncertainty {
        scenario: PathBuf,
        plan: PathBuf,
        common: CommonArgs,
    },
    Calibrate {
        scenario: PathBuf,
        case: PathBuf,
        common: CommonArgs,
    },
    Campaign {
        campaign: PathBuf,
        output: OutputArgs,
    },
    Sheet {
        scenario: PathBuf,
        port: u16,
        common: CommonArgs,
    },
    Mcp {
        mcp: McpCommand,
    },
}

#[derive(Debug)]
pub(super) struct DrawingArgs {
    pub source: PathBuf,
    pub directory: PathBuf,
    pub paper: ace_drawing::Paper,
    pub plan: Option<PathBuf>,
    pub candidate: Option<usize>,
    pub scenario: String,
    pub replay: bool,
    pub branding: Option<ace_drawing::Branding>,
    pub drawing_data: Option<PathBuf>,
    pub from_snapshot: bool,
    pub common: CommonArgs,
}

#[derive(Debug)]
pub(super) enum AnalyzeCommand {
    Point(PointArgs),
    Performance(PerformanceArgs),
}

#[derive(Debug)]
pub(super) struct PointArgs {
    pub(super) scenario: PathBuf,
    pub(super) altitude: String,
    pub(super) speed: Option<String>,
    pub(super) mach: Option<f64>,
    pub(super) mass: Option<String>,
    /// Longitudinal CG station to trim the point at.
    pub(super) cg: Option<String>,
    pub(super) configuration: String,
    pub(super) common: CommonArgs,
}

#[derive(Debug)]
pub(super) struct PerformanceArgs {
    pub(super) scenario: PathBuf,
    /// Takeoff mass for the summary and field lengths (`mission.field.takeoff_mass`).
    pub(super) mass: Option<String>,
    /// Landing mass for the landing field length (`mission.field.landing_mass`).
    pub(super) landing_mass: Option<String>,
    pub(super) common: CommonArgs,
}

#[derive(Debug)]
pub(super) struct ScenarioArgs {
    pub(super) scenario: PathBuf,
    pub(super) common: CommonArgs,
}

#[derive(Debug)]
pub(super) struct PayloadRangeArgs {
    pub(super) vehicle: PathBuf,
    pub(super) distance: String,
    pub(super) remaining: String,
    pub(super) maximum_takeoff_mass: String,
    pub(super) maximum_payload: String,
    pub(super) artifact: Option<PathBuf>,
    pub(super) output: OutputArgs,
}

#[derive(Debug)]
pub(super) struct CompareArgs {
    pub(super) vehicles: Vec<PathBuf>,
    pub(super) metrics: Vec<String>,
    pub(super) output: OutputArgs,
}

#[derive(Debug)]
pub(super) enum ProfileCommand {
    List {
        directory: PathBuf,
        profile_type: Option<String>,
        query: Option<String>,
        output: OutputArgs,
    },
    Show {
        profile_id: String,
        directory: PathBuf,
        output: OutputArgs,
    },
    Validate {
        path: PathBuf,
        output: OutputArgs,
    },
}

#[derive(Debug)]
pub(super) struct PlotArgs {
    pub(super) kind: PlotKind,
    pub(super) scenario: PathBuf,
    pub(super) artifact: Option<PathBuf>,
    pub(super) format: OutputFormat,
    pub(super) spec_output: Option<PathBuf>,
    pub(super) units: Option<String>,
    pub(super) altitude: String,
    pub(super) strict: bool,
    pub(super) seed: u64,
    pub(super) overrides: Vec<(String, String)>,
}

impl PlotArgs {
    pub(super) fn override_map(&self) -> BTreeMap<String, String> {
        self.overrides.iter().cloned().collect()
    }

    pub(super) fn output_args(&self) -> OutputArgs {
        OutputArgs {
            format: self.format,
            output: self.spec_output.clone(),
            units: self.units.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum PlotKind {
    DragPolar,
    PowerCurves,
    ThrustCurves,
    ClimbEnvelope,
    MissionMass,
    RequirementMargins,
}

impl PlotKind {
    pub(super) fn file_stem(self) -> &'static str {
        match self {
            Self::DragPolar => "drag-polar",
            Self::PowerCurves => "power-curves",
            Self::ThrustCurves => "thrust-curves",
            Self::ClimbEnvelope => "climb-envelope",
            Self::MissionMass => "mission-mass",
            Self::RequirementMargins => "requirement-margins",
        }
    }
}

#[derive(Debug)]
pub(super) struct ReportArgs {
    pub(super) run_id: Option<String>,
    pub(super) vehicle: Option<PathBuf>,
    pub(super) format: String,
    pub(super) output: OutputArgs,
}

#[derive(Debug)]
pub(super) enum McpCommand {
    Serve,
}

#[derive(Debug, Clone)]
pub(super) struct CommonArgs {
    pub(super) output: OutputArgs,
    pub(super) strict: bool,
    pub(super) seed: u64,
    pub(super) overrides: Vec<(String, String)>,
}

impl CommonArgs {
    pub(super) fn override_map(&self) -> BTreeMap<String, String> {
        self.overrides.iter().cloned().collect()
    }
}

#[derive(Debug, Clone)]
pub(super) struct OutputArgs {
    pub(super) format: OutputFormat,
    pub(super) output: Option<PathBuf>,
    pub(super) units: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputFormat {
    Table,
    Json,
    Yaml,
    Csv,
}
