//! What the inspector is told about the remote apps besides their addresses.

use alloc::{string::String, sync::Arc};
use core::fmt;

use bevy_ecs::{resource::Resource, world::World};
use bevy_platform::collections::HashMap;
use bevy_remote::{client::BrpClient, schemas::index::SchemaRegistry};

use super::RemoteSource;

/// What is known about a remote app before the inspector connects to it.
#[derive(Clone, Default)]
pub struct RemoteApp {
    /// The text in the entity tree above the entities of the app. The address if it is empty.
    pub label: String,
    /// The token that is sent with each request.
    pub token: Option<String>,
    /// The types of the app that the inspector's own app does not have.
    pub types: Option<Arc<SchemaRegistry>>,
}

impl fmt::Debug for RemoteApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteApp")
            .field("label", &self.label)
            .field("has_token", &self.token.is_some())
            .field("has_types", &self.types.is_some())
            .finish()
    }
}

/// The remote apps that more is known about than their address. The inspector does not need this for an
/// app that takes requests without a token.
///
/// Insert an app before its source is added to the [`InspectorSources`](crate::InspectorSources).
#[derive(Resource, Clone, Debug, Default)]
pub struct RemoteApps(HashMap<RemoteSource, RemoteApp>);

impl RemoteApps {
    /// Describes the app at `source`.
    pub fn insert(&mut self, source: RemoteSource, app: RemoteApp) {
        self.0.insert(source, app);
    }

    /// Forgets the app at `source`.
    pub fn remove(&mut self, source: &RemoteSource) {
        self.0.remove(source);
    }

    /// What is known about the app at `source`.
    pub fn get(&self, source: &RemoteSource) -> Option<&RemoteApp> {
        self.0.get(source)
    }
}

/// A client for the app at `source`, with its token.
pub(super) fn client(world: &World, source: &RemoteSource) -> BrpClient {
    let client = BrpClient::new(source.host.0, source.port);
    let apps = world.get_resource::<RemoteApps>();
    match apps.and_then(|apps| apps.get(source)?.token.clone()) {
        Some(token) => client.with_token(token),
        None => client,
    }
}

/// The text above the entities of `source` in the entity tree.
pub(crate) fn label(world: &World, source: &RemoteSource) -> Option<String> {
    let app = world.get_resource::<RemoteApps>()?.get(source)?;
    Some(app.label.clone()).filter(|label| !label.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn the_token_is_not_in_the_debug_text() {
        let mut apps = RemoteApps::default();
        let app = RemoteApp {
            label: "demo".into(),
            token: Some("secret".into()),
            types: None,
        };
        apps.insert(RemoteSource::localhost(1), app);
        let text = format!("{apps:?}");
        assert!(text.contains("demo") && !text.contains("secret"), "{text}");
    }
}
