//! Minimal role provider for the `counter` v1 contract.
use axiom_plugin_sdk::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct Counter {
    value: i64,
    ticks: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    #[serde(default = "one")]
    amount: i64,
}

fn one() -> i64 {
    1
}

impl Counter {
    fn persist(&self) -> PluginResult<()> {
        host::data::set(&json!({"value": self.value}))
    }
}

impl Plugin for Counter {
    fn describe() -> Description {
        Description::new()
            .command(
                Command::write("add")
                    .describe("Add amount (default 1) and return the new value.")
                    .input(json!({"type":"object","properties":{"amount":{"type":"integer"}},"additionalProperties":false}))
                    .output(json!({"type":"integer"})),
            )
            .command(
                Command::read("value")
                    .describe("Current value and fixed ticks seen.")
                    .output(json!({"type":"object","properties":{"value":{"type":"integer"},"ticks":{"type":"integer"}}})),
            )
            .command(Command::write("reset").describe("Set the value to zero."))
            .command(
                Command::write("count_entities")
                    .describe("Set the value to the number of world entities (uses world.status)."),
            )
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "add" => {
                let Add { amount } = parse(if input.is_null() { json!({}) } else { input })?;
                self.value = self
                    .value
                    .checked_add(amount)
                    .ok_or_else(|| PluginError::invalid("counter overflow"))?;
                self.persist()?;
                Ok(json!(self.value))
            }
            "value" => Ok(json!({"value": self.value, "ticks": self.ticks})),
            "reset" => {
                self.value = 0;
                self.persist()?;
                Ok(json!(0))
            }
            "count_entities" => {
                let status = host::call("world.status", json!({}))?;
                self.value = status["entities"].as_i64().unwrap_or(0);
                self.persist()?;
                Ok(json!(self.value))
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }

    fn on_start(&mut self) -> PluginResult<()> {
        if let Some((_, data)) = host::data::get()? {
            self.value = data["value"].as_i64().unwrap_or(0);
            log::info(&format!("restored value {}", self.value));
        }
        Ok(())
    }

    fn on_fixed(&mut self, _tick: u64) -> PluginResult<()> {
        self.ticks += 1;
        Ok(())
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(self)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        if let Some(previous) = load_json::<Counter>(state)? {
            *self = previous;
        }
        Ok(())
    }
}

axiom_plugin!(Counter);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;

    #[test]
    fn counts_with_a_mock_engine() {
        mock::install(|name, _| match name {
            "world.status" => Ok(json!({"entities": 7})),
            "@data_set" => Ok(Value::Null),
            _ => Err(PluginError::new("capability_denied", name)),
        });
        let mut counter = Counter::default();
        assert_eq!(
            counter.invoke("add", json!({"amount": 2})).unwrap(),
            json!(2)
        );
        assert_eq!(
            counter.invoke("count_entities", Value::Null).unwrap(),
            json!(7)
        );
        let state = counter.save_state();
        let mut next = Counter::default();
        next.load_state(&state).unwrap();
        assert_eq!(next.value, 7);
        mock::clear();
    }
}
