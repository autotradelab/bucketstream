use crate::model::EventName;
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub enum Step {
    Page(String),
    Event(EventName),
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Funnel {
    pub name: EventName,
    pub steps: Vec<Step>,
}

impl Funnel {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(2..=8).contains(&self.steps.len()) {
            return Err("Choose between two and eight funnel steps");
        }
        for step in &self.steps {
            match step {
                Step::Page(path) if path.len() > crate::config::MAX_PAGE_PATH_BYTES => {
                    return Err("Page path exceeds the collector's 2048-byte limit");
                }
                Step::Page(path)
                    if !path.starts_with('/')
                        || path.contains(['?', '#'])
                        || path.chars().any(|c| c.is_control() || c.is_whitespace()) =>
                {
                    return Err(
                        "Use an exact page path starting with / and without a query or fragment",
                    );
                }
                Step::Event(name) if name.as_str() == EventName::PAGEVIEW => {
                    return Err("Use a page step to match a pageview");
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn prepare_for_save(&mut self) -> Result<(), &'static str> {
        self.validate()?; // Reject queries and fragments before URL parsing strips them.
        self.normalize_pages()?;
        self.validate() // Percent encoding can push a valid input over the byte limit.
    }

    // Use the same HTTP URL parser as the collector. Appending to a fixed
    // origin keeps a leading double slash part of the path.
    pub(super) fn normalize_pages(&mut self) -> Result<(), &'static str> {
        for step in &mut self.steps {
            if let Step::Page(path) = step {
                let url = url::Url::parse(&format!("https://example.invalid{path}"))
                    .map_err(|_| "Invalid page path")?;
                *path = url.path().to_owned();
            }
        }
        Ok(())
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize)]
pub struct ResultRow {
    #[serde(flatten)]
    pub(super) definition: Funnel,
    pub(super) reached: Vec<u64>,
}
