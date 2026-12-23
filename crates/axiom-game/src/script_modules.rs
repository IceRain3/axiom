//! `ctx.get_module("Modules/terrain.wasm")` and what scripts do with it.
use crate::modules::{start, JobRef, ModuleRef, MAX_JOBS};
use crate::script_api::Ctx;
use crate::script_host::{lock, Cell, Timer};
use crate::script_math::{fail, Outcome};
use rhai::{Array, Dynamic, Engine, ImmutableString, NativeCallContext};

fn told<T>(result: axiom_core::Result<T>) -> Outcome<T> {
    result.or_else(|error| fail(error.0))
}

/// Call a function of a module; then the scripts it brought into the game
/// get their calls.
fn run(
    context: &NativeCallContext,
    cell: &Cell,
    module: &ModuleRef,
    name: &str,
    values: &[Dynamic],
) -> Outcome<Dynamic> {
    let result = module.0.run(cell, name, values);
    let owed = std::mem::take(&mut lock(cell).owed);
    let result = told(result)?;
    crate::script_api::run_owed(context.engine(), cell, owed)?;
    Ok(result)
}

/// Results of the background that came since the last tick. Functions to
/// call with them wait as timers that are due.
pub(crate) fn finish_jobs(cell: &Cell) {
    let waiting = std::mem::take(&mut lock(cell).jobs);
    if waiting.is_empty() {
        return;
    }
    let mut left = Vec::new();
    for job in waiting {
        match job.finish(cell) {
            None => left.push(job),
            Some(error) => {
                let mut host = lock(cell);
                match (&job.then, error) {
                    (Some((script, function)), None) => {
                        let due = host.stage.time;
                        host.timers.push(Timer {
                            script: *script,
                            function: function.clone(),
                            value: job.value(),
                            due,
                            every: None,
                            step: None,
                        });
                    }
                    (_, Some(error)) => host.log.push_as(
                        crate::behaviors::LogKind::Error,
                        None,
                        &format!("in the background: {error}"),
                    ),
                    _ => {}
                }
            }
        }
    }
    let mut host = lock(cell);
    // Those started meanwhile come after.
    left.append(&mut host.jobs);
    host.jobs = left;
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    engine.register_type_with_name::<ModuleRef>("module");
    engine.register_type_with_name::<JobRef>("job");
    let shared = cell.clone();
    engine.register_fn(
        "get_module",
        move |_: &mut Ctx, path: ImmutableString| -> Outcome<ModuleRef> {
            match lock(&shared).modules.get(path.as_str()) {
                Some(module) => Ok(ModuleRef(module.clone())),
                None => fail(format!(
                    "there is no module {path}: write its whole path in the script, it is loaded before the game starts"
                )),
            }
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "run",
        move |context: NativeCallContext,
              module: &mut ModuleRef,
              name: ImmutableString,
              values: Array|
              -> Outcome<Dynamic> { run(&context, &shared, module, &name, &values) },
    );
    let shared = cell.clone();
    engine.register_fn(
        "run",
        move |context: NativeCallContext,
              module: &mut ModuleRef,
              name: ImmutableString|
              -> Outcome<Dynamic> { run(&context, &shared, module, &name, &[]) },
    );
    let begin = |cell: &Cell,
                 module: &ModuleRef,
                 name: &str,
                 values: &Array,
                 then: Option<(usize, String)>|
     -> Outcome<JobRef> {
        if lock(cell).jobs.len() >= MAX_JOBS {
            return fail(format!(
                "at most {MAX_JOBS} functions wait in the background at once"
            ));
        }
        let (job, waiting) = told(start(&module.0, name, values, then))?;
        lock(cell).jobs.push(waiting);
        Ok(job)
    };
    let shared = cell.clone();
    engine.register_fn(
        "start",
        move |module: &mut ModuleRef, name: ImmutableString, values: Array| {
            begin(&shared, module, &name, &values, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "in_background",
        move |ctx: &mut Ctx,
              module: ModuleRef,
              name: ImmutableString,
              values: Array,
              then: ImmutableString| {
            let then = Some((ctx.script, then.to_string()));
            begin(&shared, &module, &name, &values, then)
        },
    );
    engine.register_fn("restart", |module: &mut ModuleRef| told(module.0.restart()));
    engine.register_get("stopped", |module: &mut ModuleRef| module.0.stopped());
    engine.register_get("done", |job: &mut JobRef| job.done());
    engine.register_get("result", |job: &mut JobRef| job.result());
    engine.register_get("error", |job: &mut JobRef| job.error());
    engine.register_fn("cancel", |job: &mut JobRef| job.cancel());
}
