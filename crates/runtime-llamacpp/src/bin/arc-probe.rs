//! Explicit laboratory launcher of a reviewed native AGP1 helper.
//! No product dispatch, downloads, model input, remote sockets or OS tree proof.
use ai_runtime::native_probe::{Helper, arg, err, publish};
use ai_runtime_llamacpp::arc_probe::{self, Backend, Capture, Revision};
use std::ffi::OsString;
use std::io;
use std::process::ExitCode;

const HELP: &str = "arc-probe <helper> <sha256> <private-dir> <revision> <CPU|VULKAN|SYCL> <seconds> inventory\n\
arc-probe <helper> <sha256> <private-dir> <revision> <CPU|VULKAN|SYCL> <seconds> graph <CPU|VULKAN|SYCL> <device-name> <runtime-id-or-dash>\n\
Laboratory only; trusted reviewed files/SDK/loader, one exclusive host allocation. No model or physical proof.\n";
#[derive(Debug)]
enum Mode {
    Inventory,
    Graph {
        backend: Backend,
        name: String,
        id: Option<String>,
    },
}
struct Config {
    helper: Helper,
    revision: Revision,
    variant: Backend,
    mode: Mode,
}
impl Config {
    fn parse(args: &[OsString]) -> io::Result<Self> {
        let [helper, hash, dir, revision, variant, seconds, rest @ ..] = args else {
            return Err(err("invalid arguments"));
        };
        let revision = Revision::parse(arg(revision)?).map_err(|_| err("invalid revision"))?;
        let variant = Backend::parse(arg(variant)?).map_err(|_| err("invalid variant"))?;
        let mode = match rest {
            [command] if command == "inventory" => Mode::Inventory,
            [command, backend, name, id] if command == "graph" => {
                let backend = Backend::parse(arg(backend)?).map_err(|_| err("invalid backend"))?;
                let name = arg(name)?;
                let id = arg(id)?;
                if backend != Backend::Cpu && backend != variant
                    || !arc_probe::token(name)
                    || id != "-" && !arc_probe::token(id)
                    || backend != Backend::Cpu && id == "-"
                {
                    return Err(err("invalid exact device"));
                }
                Mode::Graph {
                    backend,
                    name: name.to_owned(),
                    id: (id != "-").then(|| id.to_owned()),
                }
            }
            _ => return Err(err("invalid mode")),
        };
        let helper = Helper::reviewed(helper, hash, dir, seconds)?;
        Ok(Self {
            helper,
            revision,
            variant,
            mode,
        })
    }
    fn check(&self, capture: &Capture) -> io::Result<()> {
        match (&self.mode, capture) {
            (Mode::Inventory, Capture::Inventory(i))
                if i.revision() == &self.revision && i.variant() == self.variant =>
            {
                Ok(())
            }
            (Mode::Graph { backend, name, id }, Capture::Graph(g))
                if g.revision() == &self.revision
                    && g.variant() == self.variant
                    && g.device().backend == *backend
                    && g.device().name == *name
                    && g.device().runtime_id == *id =>
            {
                arc_probe::verify(g, 0.0).map_err(|_| err("numeric fixture mismatch"))
            }
            _ => Err(err("capture does not match request")),
        }
    }
}
async fn run(config: Config) -> io::Result<()> {
    let cap = arc_probe::MAX_CAPTURE;
    let data = match &config.mode {
        Mode::Inventory => config.helper.capture(&["inventory"], cap).await?,
        Mode::Graph { backend, name, id } => {
            config
                .helper
                .capture(
                    &["graph", backend.label(), name, id.as_deref().unwrap_or("-")],
                    cap,
                )
                .await?
        }
    };
    let capture = arc_probe::parse(&data).map_err(|_| err("invalid capture"))?;
    config.check(&capture)?;
    publish(&data)
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() || args.len() == 1 && args[0] == "--help" {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = match Config::parse(&args) {
        Ok(c) => run(c).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("arc-probe: {e}");
            ExitCode::FAILURE
        }
    }
}
