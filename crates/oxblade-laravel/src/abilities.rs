use std::collections::BTreeMap;

use laravel::auth::{Ability, Authorizable};
use laravel::url::RouteParam;
use serde::Serialize;
use serde_json::Value;

use crate::fail;

/// An already evaluated set of policy decisions, keyed by ability and model route key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, oxblade::Shape)]
#[serde(transparent)]
pub struct Abilities(BTreeMap<String, Checks>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, oxblade::Shape)]
#[serde(untagged)]
enum Checks {
    WithGlobal {
        global: bool,
        subjects: BTreeMap<String, bool>,
    },
    Subjects(BTreeMap<String, bool>),
}

impl Default for Checks {
    fn default() -> Self {
        Self::Subjects(BTreeMap::new())
    }
}

impl Checks {
    fn subjects(&mut self) -> &mut BTreeMap<String, bool> {
        match self {
            Self::Subjects(subjects) | Self::WithGlobal { subjects, .. } => subjects,
        }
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

    /// Returns a previously checked decision. A missing decision is a render error.
    pub fn allows(&self, name: &str, route_key: &str) -> laravel::Result<bool> {
        self.0
            .get(name)
            .and_then(|checks| match checks {
                Checks::Subjects(subjects) => subjects.get(route_key).copied(),
                Checks::WithGlobal { global, subjects } => subjects
                    .get(route_key)
                    .copied()
                    .or_else(|| route_key.is_empty().then_some(*global)),
            })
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
        let decisions = self
            .snapshot
            .0
            .entry(name.to_owned())
            .or_default()
            .subjects();
        for model in models {
            let key = model.to_route_param();
            decisions.insert(key, self.user.can(policy, model).await?);
        }
        Ok(self)
    }

    /// Runs a policy that takes no model and records a separate global decision.
    pub async fn check_global<Kind>(
        mut self,
        name: &str,
        policy: impl Ability<U, (), Kind>,
    ) -> laravel::Result<Self> {
        let allowed = self.user.can(policy, ()).await?;
        let checks = self.snapshot.0.entry(name.to_owned()).or_default();
        let subjects = std::mem::take(checks.subjects());
        *checks = Checks::WithGlobal {
            global: allowed,
            subjects,
        };
        Ok(self)
    }

    /// Produces the snapshot for a view model, releasing the borrow of the user.
    pub fn finish(self) -> Abilities {
        self.snapshot
    }
}

/// Looks up a previously evaluated ability in a JSON snapshot produced by [`Abilities`].
pub fn ability(snapshot: &Value, name: &str, route_key: &str) -> laravel::Result<bool> {
    subject_ability(snapshot, name, route_key).or_else(|error| {
        if route_key.is_empty() {
            global_ability(snapshot, name)
        } else {
            Err(error)
        }
    })
}

pub(crate) fn subject_ability(
    snapshot: &Value,
    name: &str,
    route_key: &str,
) -> laravel::Result<bool> {
    let checks = snapshot.get(name).ok_or_else(missing)?;
    checks
        .get("subjects")
        .filter(|value| value.is_object())
        .unwrap_or(checks)
        .get(route_key)
        .and_then(Value::as_bool)
        .ok_or_else(missing)
}

pub(crate) fn global_ability(snapshot: &Value, name: &str) -> laravel::Result<bool> {
    let checks = snapshot.get(name).ok_or_else(missing)?;
    // A legacy subject map may have a route named "global" or "". Neither is
    // proof that a policy without a subject ran.
    if !checks.get("subjects").is_some_and(Value::is_object) {
        return Err(missing());
    }
    checks
        .get("global")
        .and_then(Value::as_bool)
        .ok_or_else(missing)
}

fn missing() -> laravel::Error {
    fail("ability was not checked for the supplied route key")
}
