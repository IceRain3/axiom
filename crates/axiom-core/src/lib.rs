//! Minimal, model-independent engine composition and command discovery.
#![forbid(unsafe_code)]

mod composition;
pub mod fog;
mod lifecycle;
pub use composition::{Composition, Provider, Requirement, RoleInfo};
pub use lifecycle::{
    Application, ApplicationState, FrameReport, Phase, PhaseContext, FIXED_STEP_SECONDS,
};
use lifecycle::{Hook, PluginHooks};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[derive(Default)]
pub struct Services {
    entries: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}

impl Services {
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.entries.get(&TypeId::of::<T>())?.downcast_ref()
    }

    pub fn get_mut<T: Send + Sync + 'static>(&mut self) -> Option<&mut T> {
        self.entries.get_mut(&TypeId::of::<T>())?.downcast_mut()
    }

    /// Borrow two distinct registered native services without copying either.
    /// A duplicate type or missing service returns None.
    pub fn get_pair_mut<A: Send + Sync + 'static, B: Send + Sync + 'static>(
        &mut self,
    ) -> Option<(&mut A, &mut B)> {
        let a = TypeId::of::<A>();
        let b = TypeId::of::<B>();
        if a == b {
            return None;
        }
        let [a, b] = self.entries.get_disjoint_mut([&a, &b]);
        Some((a?.downcast_mut()?, b?.downcast_mut()?))
    }

    /// Invoke a registered command from inside a handler, lifecycle hook or
    /// sandboxed plugin host. Uses the engine's command bus, so nested calls
    /// reach the same handlers as external callers. Nesting is bounded by
    /// MAX_COMMAND_DEPTH to reject accidental recursion.
    pub fn call(&mut self, name: &str, input: Value) -> Result<Value> {
        self.dispatch(name, input, CommandAccess::Write)
    }

    /// Like call, but only read commands are accepted.
    pub fn observe(&mut self, name: &str, input: Value) -> Result<Value> {
        self.dispatch(name, input, CommandAccess::Read)
    }

    /// Describe one command reachable through the bus.
    pub fn describe(&self, name: &str) -> Result<CommandInfo> {
        let bus = self
            .get::<Bus>()
            .ok_or_else(|| Error("command bus unavailable".into()))?;
        bus.commands
            .get(name)
            .map(|command| command.info.clone())
            .ok_or_else(|| Error(format!("unknown command: {name}")))
    }

    /// All command descriptors reachable through the bus.
    pub fn commands(&self) -> Vec<CommandInfo> {
        self.get::<Bus>()
            .map(|bus| {
                bus.commands
                    .values()
                    .map(|command| command.info.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn dispatch(&mut self, name: &str, input: Value, access: CommandAccess) -> Result<Value> {
        let bus = self
            .get_mut::<Bus>()
            .ok_or_else(|| Error("command bus unavailable".into()))?;
        let command = bus
            .commands
            .get(name)
            .cloned()
            .ok_or_else(|| Error(format!("unknown command: {name}")))?;
        if access == CommandAccess::Read && command.info.access == CommandAccess::Write {
            return Err(Error(format!("command requires write access: {name}")));
        }
        if bus.depth >= MAX_COMMAND_DEPTH {
            return Err(Error(format!(
                "command nesting exceeds {MAX_COMMAND_DEPTH}: {name}"
            )));
        }
        bus.depth += 1;
        let result = match &command.handler {
            Handler::Read(handler) => handler(self, input),
            Handler::Write(handler) => handler(self, input),
        };
        if let Some(bus) = self.get_mut::<Bus>() {
            bus.depth = bus.depth.saturating_sub(1);
        }
        result
    }
}

/// Maximum nesting of commands invoked through Services::call.
pub const MAX_COMMAND_DEPTH: u32 = 16;

/// Engine-owned command table visible to handlers through Services. It can
/// only be constructed by the engine; plugins cannot register or replace it.
pub struct Bus {
    commands: Arc<BTreeMap<String, Arc<Command>>>,
    depth: u32,
}

/// Read commands receive shared services; write commands receive mutable services.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandAccess {
    Read,
    Write,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandInfo {
    pub name: String,
    pub plugin: &'static str,
    pub access: CommandAccess,
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Value,
}

type WriteHandler = Box<dyn Fn(&mut Services, Value) -> Result<Value> + Send + Sync>;
type ReadHandler = Box<dyn Fn(&Services, Value) -> Result<Value> + Send + Sync>;

enum Handler {
    Read(ReadHandler),
    Write(WriteHandler),
}

struct Command {
    info: CommandInfo,
    handler: Handler,
}

pub trait Plugin {
    fn name(&self) -> &'static str;

    fn dependencies(&self) -> &'static [&'static str] {
        &[]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()>;
}

/// Registration is staged until the plugin has built successfully.
pub struct PluginContext {
    namespace: &'static str,
    services: Services,
    commands: BTreeMap<String, Command>,
    hooks: Vec<Hook>,
}

impl PluginContext {
    /// Register one native lifecycle callback per phase. It runs only in an
    /// Application host, never when the raw Engine is used manually.
    pub fn on_phase(
        &mut self,
        phase: Phase,
        handler: impl FnMut(&mut Services, PhaseContext) -> Result<()> + Send + Sync + 'static,
    ) -> Result<()> {
        if self.hooks.iter().any(|hook| hook.phase == phase) {
            return Err(Error("duplicate lifecycle phase in plugin".into()));
        }
        self.hooks.push(Hook {
            phase,
            handler: Box::new(handler),
        });
        Ok(())
    }

    pub fn service<T: Send + Sync + 'static>(&mut self, value: T) -> Result<()> {
        let id = TypeId::of::<T>();
        if self.services.entries.contains_key(&id) {
            return Err(Error("duplicate service type in plugin".into()));
        }
        self.services.entries.insert(id, Box::new(value));
        Ok(())
    }

    pub fn command(
        &mut self,
        name: &str,
        description: &str,
        input_schema: Value,
        output_schema: Value,
        handler: impl Fn(&mut Services, Value) -> Result<Value> + Send + Sync + 'static,
    ) -> Result<()> {
        self.register_command(
            name,
            description,
            input_schema,
            output_schema,
            Handler::Write(Box::new(handler)),
        )
    }

    /// Register an observation with shared service access. Native plugins must
    /// still avoid interior mutability, external side effects and hidden state.
    pub fn read_command(
        &mut self,
        name: &str,
        description: &str,
        input_schema: Value,
        output_schema: Value,
        handler: impl Fn(&Services, Value) -> Result<Value> + Send + Sync + 'static,
    ) -> Result<()> {
        self.register_command(
            name,
            description,
            input_schema,
            output_schema,
            Handler::Read(Box::new(handler)),
        )
    }

    fn register_command(
        &mut self,
        name: &str,
        description: &str,
        input_schema: Value,
        output_schema: Value,
        handler: Handler,
    ) -> Result<()> {
        if !valid_identifier(name) {
            return Err(Error(format!("invalid command identifier: {name}")));
        }
        let name = format!("{}.{name}", self.namespace);
        if self.commands.contains_key(&name) {
            return Err(Error(format!("duplicate command: {name}")));
        }
        let info = CommandInfo {
            name: name.clone(),
            plugin: self.namespace,
            access: match &handler {
                Handler::Read(_) => CommandAccess::Read,
                Handler::Write(_) => CommandAccess::Write,
            },
            description: description.into(),
            input_schema,
            output_schema,
        };
        self.commands.insert(name, Command { info, handler });
        Ok(())
    }
}

fn valid_identifier(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[derive(Debug, Serialize)]
pub struct PluginInfo<'a> {
    pub name: &'a str,
    pub dependencies: &'a [&'a str],
    pub commands: Vec<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct EngineInfo<'a> {
    pub protocol_version: u32,
    pub plugins: Vec<&'a str>,
    pub plugin_details: Vec<PluginInfo<'a>>,
    pub commands: Vec<&'a CommandInfo>,
}

#[derive(Default)]
pub struct Engine {
    plugins: BTreeMap<&'static str, &'static [&'static str]>,
    services: Services,
    commands: BTreeMap<String, Arc<Command>>,
    lifecycle: Vec<PluginHooks>,
    sealed: bool,
    roles: BTreeMap<&'static str, RoleInfo>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add<P: Plugin>(&mut self, plugin: P) -> Result<&mut Self> {
        self.add_ref(&plugin)
    }

    fn add_ref(&mut self, plugin: &dyn Plugin) -> Result<&mut Self> {
        if self.sealed {
            return Err(Error("application composition is sealed".into()));
        }
        let name = plugin.name();
        if !valid_identifier(name) || self.plugins.contains_key(name) {
            return Err(Error(format!("invalid or duplicate plugin: {name}")));
        }
        let dependencies = plugin.dependencies();
        for dependency in dependencies {
            if !self.plugins.contains_key(dependency) {
                return Err(Error(format!("missing dependency: {dependency}")));
            }
        }

        let mut context = PluginContext {
            namespace: name,
            services: Services::default(),
            commands: BTreeMap::new(),
            hooks: Vec::new(),
        };
        plugin.build(&mut context)?;

        if context
            .services
            .entries
            .keys()
            .any(|id| self.services.entries.contains_key(id))
        {
            return Err(Error("service type already registered".into()));
        }

        self.services.entries.extend(context.services.entries);
        self.commands.extend(
            context
                .commands
                .into_iter()
                .map(|(name, command)| (name, Arc::new(command))),
        );
        self.services.entries.insert(
            TypeId::of::<Bus>(),
            Box::new(Bus {
                commands: Arc::new(self.commands.clone()),
                depth: 0,
            }),
        );
        self.plugins.insert(name, dependencies);
        self.lifecycle.push(PluginHooks {
            name,
            hooks: context.hooks,
        });
        Ok(self)
    }

    /// Selected native provider metadata, separate from legacy command discovery.
    pub fn roles(&self) -> impl Iterator<Item = &RoleInfo> {
        self.roles.values()
    }

    pub fn role(&self, role: &str) -> Option<&RoleInfo> {
        self.roles.get(role)
    }

    pub fn inspect(&self) -> EngineInfo<'_> {
        EngineInfo {
            protocol_version: 1,
            plugins: self.plugins.keys().copied().collect(),
            plugin_details: self
                .plugins
                .iter()
                .map(|(&name, &dependencies)| PluginInfo {
                    name,
                    dependencies,
                    commands: self
                        .commands
                        .values()
                        .filter(|command| command.info.plugin == name)
                        .map(|command| command.info.name.as_str())
                        .collect(),
                })
                .collect(),
            commands: self
                .commands
                .values()
                .map(|command| &command.info)
                .collect(),
        }
    }

    pub fn describe(&self, name: &str) -> Result<&CommandInfo> {
        self.commands
            .get(name)
            .map(|command| &command.info)
            .ok_or_else(|| Error(format!("unknown command: {name}")))
    }

    /// Invoke only a registered read handler through an immutable engine reference.
    pub fn observe(&self, name: &str, input: Value) -> Result<Value> {
        let command = self
            .commands
            .get(name)
            .ok_or_else(|| Error(format!("unknown command: {name}")))?;
        match &command.handler {
            Handler::Read(handler) => handler(&self.services, input),
            Handler::Write(_) => Err(Error(format!("command requires write access: {name}"))),
        }
    }

    /// The caller must enforce trust and permissions. Schemas describe the
    /// command contract; handlers currently validate their own inputs.
    pub fn invoke(&mut self, name: &str, input: Value) -> Result<Value> {
        let command = self
            .commands
            .get(name)
            .ok_or_else(|| Error(format!("unknown command: {name}")))?;
        match &command.handler {
            Handler::Read(handler) => handler(&self.services, input),
            Handler::Write(handler) => handler(&mut self.services, input),
        }
    }

    pub fn services(&self) -> &Services {
        &self.services
    }

    /// Trusted native callers may access services directly at safe boundaries.
    /// This is not part of the untrusted agent command interface.
    pub fn services_mut(&mut self) -> &mut Services {
        &mut self.services
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Counter(u64);
    struct CounterPlugin;

    impl Plugin for CounterPlugin {
        fn name(&self) -> &'static str {
            "counter"
        }

        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(Counter(0))?;
            context.read_command(
                "value",
                "Read the counter.",
                json!({}),
                json!({"type":"integer"}),
                |services, _| {
                    Ok(json!(
                        services
                            .get::<Counter>()
                            .ok_or_else(|| Error("missing counter".into()))?
                            .0
                    ))
                },
            )?;
            context.command(
                "increment",
                "Increment the counter.",
                json!({"type": "integer", "minimum": 0}),
                json!({"type": "integer", "minimum": 0}),
                |services, input| {
                    let amount = input.as_u64().ok_or_else(|| Error("expected u64".into()))?;
                    let counter = services
                        .get_mut::<Counter>()
                        .ok_or_else(|| Error("missing counter".into()))?;
                    counter.0 = counter
                        .0
                        .checked_add(amount)
                        .ok_or_else(|| Error("counter overflow".into()))?;
                    Ok(json!(counter.0))
                },
            )
        }
    }

    struct Dependent;

    impl Plugin for Dependent {
        fn name(&self) -> &'static str {
            "dependent"
        }

        fn dependencies(&self) -> &'static [&'static str] {
            &["counter"]
        }

        fn build(&self, _: &mut PluginContext) -> Result<()> {
            Ok(())
        }
    }

    struct Failing;

    impl Plugin for Failing {
        fn name(&self) -> &'static str {
            "failing"
        }

        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(42_u32)?;
            Err(Error("intentional failure".into()))
        }
    }

    #[test]
    fn discovers_and_invokes_commands() {
        let mut engine = Engine::new();
        engine.add(CounterPlugin).unwrap();
        assert_eq!(engine.inspect().commands[0].name, "counter.increment");
        assert_eq!(
            engine.invoke("counter.increment", json!(2)).unwrap(),
            json!(2)
        );
        assert_eq!(
            engine.invoke("counter.increment", json!(3)).unwrap(),
            json!(5)
        );
        assert!(engine.invoke("counter.increment", json!("bad")).is_err());
        assert_eq!(engine.services().get::<Counter>().unwrap().0, 5);
    }

    #[test]
    fn enforces_dependencies_and_unique_plugins() {
        let mut engine = Engine::new();
        assert!(engine.add(Dependent).is_err());
        engine.add(CounterPlugin).unwrap();
        engine.add(Dependent).unwrap();
        assert!(engine.add(CounterPlugin).is_err());
        assert_eq!(engine.inspect().plugins, vec!["counter", "dependent"]);
    }

    #[test]
    fn failed_registration_is_not_committed() {
        let mut engine = Engine::new();
        assert!(engine.add(Failing).is_err());
        assert!(engine.services().get::<u32>().is_none());
        assert!(engine.inspect().plugins.is_empty());
    }

    #[test]
    fn observation_rejects_writes_and_describes_dependencies() {
        let mut engine = Engine::new();
        engine.add(CounterPlugin).unwrap().add(Dependent).unwrap();
        assert_eq!(
            engine.describe("counter.increment").unwrap().access,
            CommandAccess::Write
        );
        assert_eq!(
            engine.describe("counter.value").unwrap().access,
            CommandAccess::Read
        );
        assert_eq!(engine.describe("counter.value").unwrap().plugin, "counter");
        assert!(engine.observe("counter.increment", json!(5)).is_err());
        assert_eq!(
            engine.observe("counter.value", json!({})).unwrap(),
            json!(0)
        );
        engine.invoke("counter.increment", json!(3)).unwrap();
        assert_eq!(
            engine.observe("counter.value", json!({})).unwrap(),
            json!(3)
        );
        assert_eq!(
            engine.inspect().plugin_details[1].dependencies,
            &["counter"]
        );
        assert_eq!(
            engine.inspect().plugin_details[0].commands,
            ["counter.increment", "counter.value"]
        );
        assert!(engine.describe("unknown").is_err());
    }

    #[test]
    fn unknown_command_is_an_error() {
        assert!(Engine::new()
            .invoke("missing.command", Value::Null)
            .is_err());
    }
}

#[cfg(test)]
mod pair_tests {
    use super::*;

    #[test]
    fn distinct_services_can_be_borrowed_together() {
        let mut services = Services::default();
        services
            .entries
            .insert(TypeId::of::<u32>(), Box::new(1_u32));
        services
            .entries
            .insert(TypeId::of::<u64>(), Box::new(2_u64));
        let (a, b) = services.get_pair_mut::<u32, u64>().unwrap();
        *a += 1;
        *b += 2;
        assert_eq!(services.get::<u32>(), Some(&2));
        assert_eq!(services.get::<u64>(), Some(&4));
        assert!(services.get_pair_mut::<u32, u32>().is_none());
        assert!(services.get_pair_mut::<u32, i32>().is_none());
    }
}

#[cfg(test)]
mod bus_tests {
    use super::*;
    use serde_json::json;

    struct Total(i64);
    struct Store;

    impl Plugin for Store {
        fn name(&self) -> &'static str {
            "store"
        }

        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(Total(0))?;
            context.read_command("total", "Read.", json!({}), json!({}), |services, _| {
                Ok(json!(services.get::<Total>().map(|t| t.0)))
            })?;
            context.command("add", "Add.", json!({}), json!({}), |services, input| {
                let total = services
                    .get_mut::<Total>()
                    .ok_or_else(|| Error("missing total".into()))?;
                total.0 += input.as_i64().unwrap_or(0);
                Ok(json!(total.0))
            })
        }
    }

    struct Caller;

    impl Plugin for Caller {
        fn name(&self) -> &'static str {
            "caller"
        }

        fn dependencies(&self) -> &'static [&'static str] {
            &["store"]
        }

        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.command(
                "twice",
                "Add twice.",
                json!({}),
                json!({}),
                |services, input| {
                    services.call("store.add", input.clone())?;
                    services.call("store.add", input)
                },
            )?;
            context.command(
                "sneaky",
                "Write via observe.",
                json!({}),
                json!({}),
                |services, _| services.observe("store.add", json!(1)),
            )?;
            context.command(
                "loop",
                "Recurse forever.",
                json!({}),
                json!({}),
                |services, _| services.call("caller.loop", json!({})),
            )
        }
    }

    fn engine() -> Engine {
        let mut engine = Engine::new();
        engine.add(Store).unwrap().add(Caller).unwrap();
        engine
    }

    #[test]
    fn handlers_call_other_commands_through_bus() {
        let mut engine = engine();
        assert_eq!(engine.invoke("caller.twice", json!(5)).unwrap(), json!(10));
        assert_eq!(engine.observe("store.total", json!({})).unwrap(), json!(10));
        assert_eq!(
            engine
                .services_mut()
                .observe("store.total", json!({}))
                .unwrap(),
            json!(10)
        );
        assert_eq!(
            engine.services().describe("store.add").unwrap().access,
            CommandAccess::Write
        );
        assert_eq!(engine.services().commands().len(), 5);
    }

    #[test]
    fn bus_enforces_read_access_and_depth() {
        let mut engine = engine();
        let error = engine.invoke("caller.sneaky", json!({})).unwrap_err();
        assert!(error.0.contains("requires write access"));
        assert_eq!(engine.observe("store.total", json!({})).unwrap(), json!(0));
        let error = engine.invoke("caller.loop", json!({})).unwrap_err();
        assert!(error.0.contains("nesting exceeds"));
        // Depth is restored after a failed chain.
        assert_eq!(engine.invoke("caller.twice", json!(1)).unwrap(), json!(2));
        assert!(engine
            .services_mut()
            .call("missing.cmd", json!({}))
            .is_err());
        assert!(Services::default().call("store.add", json!(1)).is_err());
    }
}
