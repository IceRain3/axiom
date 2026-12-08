//! Static Rust provider selection at a host boundary, before Application sealing.
use crate::{valid_identifier, Engine, Error, Plugin, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_ROLES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Requirement {
    pub role: &'static str,
    /// Exact contract revision; implementation versions are independent.
    pub revision: u32,
}

impl Requirement {
    pub const fn new(role: &'static str, revision: u32) -> Self {
        Self { role, revision }
    }

    fn validate(self) -> Result<()> {
        if self.role.len() > 64 || !valid_identifier(self.role) || self.revision == 0 {
            return Err(Error("invalid native role requirement".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RoleInfo {
    pub role: &'static str,
    pub revision: u32,
    pub implementation: &'static str,
    pub implementation_version: u32,
    pub requires: &'static [Requirement],
}

/// A trusted native plugin implementing a host-selectable role. Plugin::name
/// is the stable role namespace, not the implementation identity.
pub struct Provider<'a> {
    info: RoleInfo,
    plugin: Box<dyn Plugin + 'a>,
}

impl<'a> Provider<'a> {
    pub fn new(
        plugin: impl Plugin + 'a,
        revision: u32,
        implementation: &'static str,
        implementation_version: u32,
        requires: &'static [Requirement],
    ) -> Result<Self> {
        let role = plugin.name();
        Requirement::new(role, revision).validate()?;
        if implementation.len() > 64
            || !valid_identifier(implementation)
            || implementation_version == 0
        {
            return Err(Error("invalid native provider identity".into()));
        }
        let mut names = BTreeSet::new();
        for requirement in requires {
            requirement.validate()?;
            if requirement.role == role || !names.insert(requirement.role) {
                return Err(Error("duplicate or self role dependency".into()));
            }
        }
        let dependencies = plugin.dependencies();
        if dependencies.len() != names.len()
            || dependencies.iter().copied().collect::<BTreeSet<_>>() != names
        {
            return Err(Error(
                "provider requirements must match plugin dependencies".into(),
            ));
        }
        Ok(Self {
            info: RoleInfo {
                role,
                revision,
                implementation,
                implementation_version,
                requires,
            },
            plugin: Box::new(plugin),
        })
    }

    pub fn info(&self) -> RoleInfo {
        self.info
    }
}

/// A host-owned selection, not a dynamic loader. A required role must have
/// one compatible provider. Optional roles can be omitted before build.
/// Composition constructs a fresh Engine, so failed builds expose no
/// partially registered engine. External side effects are not rolled back.
#[derive(Default)]
pub struct Composition<'a> {
    selected: BTreeMap<&'static str, Provider<'a>>,
    required: BTreeMap<&'static str, u32>,
}

impl<'a> Composition<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn require(&mut self, requirement: Requirement) -> Result<&mut Self> {
        requirement.validate()?;
        if self
            .required
            .get(requirement.role)
            .is_some_and(|revision| *revision != requirement.revision)
        {
            return Err(Error("conflicting required role revisions".into()));
        }
        if !self.required.contains_key(requirement.role) && self.required.len() >= MAX_ROLES {
            return Err(Error("required role capacity exceeded".into()));
        }
        self.required.insert(requirement.role, requirement.revision);
        Ok(self)
    }

    pub fn select(&mut self, provider: Provider<'a>) -> Result<&mut Self> {
        if self.selected.contains_key(provider.info.role) || self.selected.len() >= MAX_ROLES {
            return Err(Error("duplicate selected role or capacity exceeded".into()));
        }
        self.selected.insert(provider.info.role, provider);
        Ok(self)
    }

    /// Replace a selected default before any plugin builds. A different
    /// revision requires explicit selection of a different host contract.
    pub fn replace(&mut self, provider: Provider<'a>) -> Result<&mut Self> {
        let previous = self
            .selected
            .get(provider.info.role)
            .ok_or_else(|| Error("no selected role to replace".into()))?;
        if previous.info.revision != provider.info.revision {
            return Err(Error("replacement role revision mismatch".into()));
        }
        self.selected.insert(provider.info.role, provider);
        Ok(self)
    }

    pub fn disable(&mut self, role: &str) -> Result<&mut Self> {
        if self.required.contains_key(role)
            || self.selected.values().any(|provider| {
                provider
                    .info
                    .requires
                    .iter()
                    .any(|requirement| requirement.role == role)
            })
        {
            return Err(Error("cannot disable required native role".into()));
        }
        self.selected
            .remove(role)
            .ok_or_else(|| Error("unknown selected role".into()))?;
        Ok(self)
    }

    fn check(&self, requirement: Requirement) -> Result<()> {
        if !self
            .selected
            .get(requirement.role)
            .is_some_and(|provider| provider.info.revision == requirement.revision)
        {
            return Err(Error(format!(
                "missing or incompatible role: {} revision {}",
                requirement.role, requirement.revision
            )));
        }
        Ok(())
    }

    /// Validate every requirement and return deterministic dependency order.
    /// No plugin build is called during this step.
    pub fn order(&self) -> Result<Vec<&'static str>> {
        for (&role, &revision) in &self.required {
            self.check(Requirement::new(role, revision))?;
        }
        for provider in self.selected.values() {
            for requirement in provider.info.requires {
                self.check(*requirement)?;
            }
        }
        let mut order = Vec::with_capacity(self.selected.len());
        let mut emitted = BTreeSet::new();
        while order.len() < self.selected.len() {
            let next = self
                .selected
                .iter()
                .find(|(role, provider)| {
                    !emitted.contains(*role)
                        && provider
                            .info
                            .requires
                            .iter()
                            .all(|requirement| emitted.contains(requirement.role))
                })
                .map(|(&role, _)| role)
                .ok_or_else(|| Error("native role dependency cycle".into()))?;
            emitted.insert(next);
            order.push(next);
        }
        Ok(order)
    }

    pub fn build(self) -> Result<Engine> {
        let order = self.order()?;
        let mut engine = Engine::new();
        for role in order {
            let provider = &self.selected[role];
            if provider.plugin.name() != provider.info.role {
                return Err(Error(
                    "native provider role changed during composition".into(),
                ));
            }
            engine.add_ref(provider.plugin.as_ref())?;
            engine.roles.insert(role, provider.info);
        }
        Ok(engine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Application, Phase, PluginContext, FIXED_STEP_SECONDS};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static VALUE_REQUIREMENT: [Requirement; 1] = [Requirement::new("value", 1)];
    static A_REQUIREMENT: [Requirement; 1] = [Requirement::new("a", 1)];
    static B_REQUIREMENT: [Requirement; 1] = [Requirement::new("b", 1)];

    struct ValueService(u32);
    struct DefaultValue;
    struct CustomValue;

    impl Plugin for DefaultValue {
        fn name(&self) -> &'static str {
            "value"
        }
        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(ValueService(1))
        }
    }

    impl Plugin for CustomValue {
        fn name(&self) -> &'static str {
            "value"
        }
        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(ValueService(10))
        }
    }

    struct Consumer;
    impl Plugin for Consumer {
        fn name(&self) -> &'static str {
            "consumer"
        }
        fn dependencies(&self) -> &'static [&'static str] {
            &["value"]
        }
        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.on_phase(Phase::Fixed, |services, _| {
                services
                    .get_mut::<ValueService>()
                    .ok_or_else(|| Error("missing value service".into()))?
                    .0 += 1;
                Ok(())
            })?;
            context.read_command(
                "value",
                "Read the shared value",
                json!({}),
                json!({"type":"integer"}),
                |services, _| {
                    Ok(json!(
                        services
                            .get::<ValueService>()
                            .ok_or_else(|| Error("missing value service".into()))?
                            .0
                    ))
                },
            )
        }
    }

    #[test]
    fn replacement_preserves_role_dependency_and_typed_service() {
        let mut plan = Composition::new();
        plan.require(Requirement::new("value", 1))
            .unwrap()
            .select(
                Provider::new(Consumer, 1, "consumer", 1, &VALUE_REQUIREMENT).unwrap(),
            )
            .unwrap()
            .select(Provider::new(DefaultValue, 1, "default_value", 1, &[]).unwrap())
            .unwrap();
        assert!(plan.disable("value").is_err());
        assert!(plan
            .replace(Provider::new(CustomValue, 2, "custom_value", 1, &[]).unwrap())
            .is_err());
        plan.replace(Provider::new(CustomValue, 1, "custom_value", 3, &[]).unwrap())
            .unwrap();
        assert_eq!(plan.order().unwrap(), ["value", "consumer"]);
        let mut app = Application::new(plan.build().unwrap());
        assert_eq!(
            app.engine().role("value").unwrap().implementation,
            "custom_value"
        );
        app.start().unwrap();
        app.advance(FIXED_STEP_SECONDS).unwrap();
        assert_eq!(
            app.engine().observe("consumer.value", json!({})).unwrap(),
            json!(11)
        );
        assert!(app.engine_mut().add(DefaultValue).is_err());
        app.shutdown().unwrap();
    }

    struct Named<'a> {
        name: &'static str,
        dependencies: &'static [&'static str],
        builds: &'a AtomicUsize,
    }

    impl Plugin for Named<'_> {
        fn name(&self) -> &'static str {
            self.name
        }
        fn dependencies(&self) -> &'static [&'static str] {
            self.dependencies
        }
        fn build(&self, _: &mut PluginContext) -> Result<()> {
            self.builds.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn invalid_graph_is_rejected_before_any_build() {
        let builds = AtomicUsize::new(0);
        let mut plan = Composition::new();
        let a = Named {
            name: "a",
            dependencies: &["b"],
            builds: &builds,
        };
        let b = Named {
            name: "b",
            dependencies: &["a"],
            builds: &builds,
        };
        plan.select(Provider::new(a, 1, "a", 1, &B_REQUIREMENT).unwrap())
            .unwrap();
        assert!(plan.order().is_err());
        plan.select(Provider::new(b, 1, "b", 1, &A_REQUIREMENT).unwrap())
            .unwrap();
        assert!(plan.build().is_err());
        assert_eq!(builds.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn optional_roles_can_be_disabled_and_requirements_are_explicit() {
        let mut plan = Composition::new();
        assert!(Provider::new(Consumer, 1, "consumer", 1, &[]).is_err());
        plan.select(Provider::new(DefaultValue, 1, "default_value", 1, &[]).unwrap())
            .unwrap();
        plan.disable("value").unwrap();
        assert!(plan.order().unwrap().is_empty());
        plan.require(Requirement::new("value", 1)).unwrap();
        assert!(plan.build().is_err());
    }
}
