//! Minimal, model-independent engine composition and command discovery.
#![forbid(unsafe_code)]

use serde::Serialize;
use serde_json::Value;
use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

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
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Value,
}

type Handler = Box<dyn Fn(&mut Services, Value) -> Result<Value> + Send + Sync>;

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
}

impl PluginContext {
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
        if !valid_identifier(name) {
            return Err(Error(format!("invalid command identifier: {name}")));
        }
        let name = format!("{}.{name}", self.namespace);
        if self.commands.contains_key(&name) {
            return Err(Error(format!("duplicate command: {name}")));
        }
        let info = CommandInfo {
            name: name.clone(),
            description: description.into(),
            input_schema,
            output_schema,
        };
        self.commands.insert(
            name,
            Command {
                info,
                handler: Box::new(handler),
            },
        );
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
pub struct EngineInfo<'a> {
    pub protocol_version: u32,
    pub plugins: Vec<&'a str>,
    pub commands: Vec<&'a CommandInfo>,
}

#[derive(Default)]
pub struct Engine {
    plugins: BTreeMap<&'static str, &'static [&'static str]>,
    services: Services,
    commands: BTreeMap<String, Command>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add<P: Plugin>(&mut self, plugin: P) -> Result<&mut Self> {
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
        self.commands.extend(context.commands);
        self.plugins.insert(name, dependencies);
        Ok(self)
    }

    pub fn inspect(&self) -> EngineInfo<'_> {
        EngineInfo {
            protocol_version: 1,
            plugins: self.plugins.keys().copied().collect(),
            commands: self
                .commands
                .values()
                .map(|command| &command.info)
                .collect(),
        }
    }

    /// The caller must enforce trust and permissions. Schemas describe the
    /// command contract; handlers currently validate their own inputs.
    pub fn invoke(&mut self, name: &str, input: Value) -> Result<Value> {
        let command = self
            .commands
            .get(name)
            .ok_or_else(|| Error(format!("unknown command: {name}")))?;
        (command.handler)(&mut self.services, input)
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
    fn unknown_command_is_an_error() {
        assert!(Engine::new()
            .invoke("missing.command", Value::Null)
            .is_err());
    }
}
