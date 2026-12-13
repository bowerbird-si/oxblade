use std::collections::BTreeMap;

use laravel::auth::{Ability, Authorizable};
use laravel::url::RouteParam;
use serde::Serialize;
use serde_json::Value;

use crate::fail;

/// An already evaluated set of policy decisions, keyed by ability and model route key.
///
/// Missing entries fail closed so templates cannot accidentally treat an unchecked model as
/// authorized:
///
/// ```
/// use oxblade_laravel::Abilities;
///
/// let snapshot = Abilities::default();
/// assert!(snapshot.allows("update", "post-1").is_err());
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Abilities(BTreeMap<String, BTreeMap<String, bool>>);

impl oxblade::Shape for Abilities {
    fn describe(
        registry: &mut oxblade::shape::TypeRegistry,
        direction: oxblade::shape::Direction,
    ) -> oxblade::shape::TypeDesc {
        registry.define::<Self>(
            direction,
            "Abilities",
            oxblade::shape::SourceLocation {
                file: file!(),
                line: line!(),
                column: column!(),
            },
            |registry| {
                <BTreeMap<String, BTreeMap<String, bool>> as oxblade::Shape>::describe(
                    registry, direction,
                )
            },
        )
    }
}

impl Abilities {
    /// Starts evaluating policies for the given user.
    pub fn for_user<U: Authorizable>(user: &U) -> AbilityChecks<'_, U> {
        AbilityChecks {
            user,
            snapshot: Self::default(),
        }
    }

    pub(crate) fn charge_snapshot(
        &self,
        budget: &oxblade::engine::RenderBudget,
    ) -> oxblade::error::Result<()> {
        for (ability, subjects) in &self.0 {
            budget.charge_work(1)?;
            budget.charge_work(ability.len())?;
            for subject in subjects.keys() {
                budget.charge_work(1)?;
                budget.charge_work(subject.len())?;
            }
        }
        Ok(())
    }

    /// Returns a previously checked decision. A missing decision is a render error.
    pub fn allows(&self, name: &str, route_key: &str) -> laravel::Result<bool> {
        self.0
            .get(name)
            .and_then(|checks| checks.get(route_key))
            .copied()
            .ok_or_else(missing)
    }
}

/// A policy evaluator that borrows the user only while the handler builds the view data.
pub struct AbilityChecks<'a, U> {
    user: &'a U,
    snapshot: Abilities,
}

impl<U: Authorizable> AbilityChecks<'_, U> {
    /// Runs a framework policy for each model and records every grant or denial.
    ///
    /// The name is explicit because framework policy function values carry no public name.
    /// Each model supplies the same route key it uses for framework URL generation.
    pub async fn check<'models, Model: RouteParam + Sync + 'models, Kind>(
        mut self,
        name: &str,
        policy: impl Ability<U, &'models Model, Kind>,
        models: &'models [Model],
    ) -> laravel::Result<Self> {
        let decisions = self.snapshot.0.entry(name.to_owned()).or_default();
        for model in models {
            let key = model.to_route_param();
            decisions.insert(key, self.user.can(policy, model).await?);
        }
        Ok(self)
    }

    /// Runs a policy that takes no model, using the empty route key for the decision.
    pub async fn check_global<Kind>(
        mut self,
        name: &str,
        policy: impl Ability<U, (), Kind>,
    ) -> laravel::Result<Self> {
        let allowed = self.user.can(policy, ()).await?;
        self.snapshot
            .0
            .entry(name.to_owned())
            .or_default()
            .insert(String::new(), allowed);
        Ok(self)
    }

    /// Produces the snapshot for a view model, releasing the borrow of the user.
    pub fn finish(self) -> Abilities {
        self.snapshot
    }
}

/// Looks up a previously evaluated ability in a JSON snapshot produced by [`Abilities`].
pub fn ability(snapshot: &Value, name: &str, route_key: &str) -> laravel::Result<bool> {
    snapshot
        .get(name)
        .and_then(|checks| checks.get(route_key))
        .and_then(Value::as_bool)
        .ok_or_else(missing)
}

fn missing() -> laravel::Error {
    fail("ability was not checked for the supplied route key")
}
