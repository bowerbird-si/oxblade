use std::{collections::BTreeMap, path::Path};

use crate::{
    error::Result,
    loader::{FilesystemLoader, Loader, MemoryLoader, Source},
};

pub(crate) struct ComponentFixtures {
    pub(crate) memory: MemoryLoader,
    filesystem: FilesystemLoader,
}

impl ComponentFixtures {
    pub(crate) fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap_or_else(|| Path::new("."))
            .join("conformance/markers/component-views");
        Self {
            memory: MemoryLoader::new()
                .view("widgets@if.alert", "OK")
                .view("widgets@if.group.item.item", "OK")
                .view("widgets@endif.panel.index", "OK"),
            filesystem: FilesystemLoader::new(&root)
                .namespace("wp66-package", root.join("package@if"))
                .anonymous_path(root.join("paths@if"))
                .prefixed_anonymous_path("wp66-path", root.join("paths@endif"))
                .prefixed_anonymous_path("wp66-path", root.join("paths@endif-second")),
        }
    }

    pub(crate) fn namespaces() -> BTreeMap<String, String> {
        [("ui", "widgets@if"), ("ending", "widgets@endif")]
            .into_iter()
            .map(|(prefix, directory)| (prefix.to_owned(), directory.to_owned()))
            .collect()
    }
}

impl Loader for ComponentFixtures {
    fn load(&self, name: &str) -> Result<Source> {
        if let Some(source) = self.memory.find(name)? {
            return Ok(source);
        }
        self.filesystem.load(name)
    }

    fn find(&self, name: &str) -> Result<Option<Source>> {
        let memory = self.memory.find(name)?;
        if memory.is_some() || name.contains('@') {
            return Ok(memory);
        }
        self.filesystem.find(name)
    }

    fn find_component(&self, name: &str) -> Result<Option<Source>> {
        if let Some(source) = self.memory.find_component(name)? {
            return Ok(Some(source));
        }
        self.filesystem.find_component(name)
    }

    fn marker_view_exists(&self, name: &str) -> bool {
        self.memory.marker_view_exists(name) || self.filesystem.marker_view_exists(name)
    }

    fn marker_anonymous_path_view(&self, tag: &str) -> Option<String> {
        self.filesystem.marker_anonymous_path_view(tag)
    }
}
