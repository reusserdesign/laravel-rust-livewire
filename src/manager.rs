//! [`LivewireManager`], the service that mounts, updates, and renders components, as
//! `LivewireManager` does in PHP.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use laravel::http::Request;

use crate::component::{Definition, Params};
use crate::config::LivewireConfig;
use crate::snapshot::Signer;

/// The service that mounts, updates, and renders components. Handlers reach it with
/// `Inject<LivewireManager>`, or anywhere in a request with [`manager`](crate::manager).
#[derive(Clone)]
pub struct LivewireManager(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub config: LivewireConfig,
    pub signer: Signer,
    pub debug: bool,
    pub components: BTreeMap<String, Definition>,
    pub asset_hash: String,
}

impl fmt::Debug for LivewireManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LivewireManager")
            .field("prefix", &self.0.config.prefix)
            .field("components", &self.0.components.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl LivewireManager {
    pub(crate) fn new(
        config: LivewireConfig,
        key: Vec<u8>,
        debug: bool,
        components: BTreeMap<String, Definition>,
    ) -> Self {
        Self(Arc::new(Inner {
            config,
            signer: Signer::new(key),
            debug,
            components,
            asset_hash: crate::assets::asset_version(),
        }))
    }

    /// The package's settings.
    #[must_use]
    pub fn config(&self) -> &LivewireConfig {
        &self.0.config
    }

    /// Whether a component is registered under `name`.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.0.components.contains_key(name)
    }

    /// The registered component names, in order.
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.0.components.keys().map(String::as_str).collect()
    }

    /// The view a component named `name` renders when it names none, such as
    /// `livewire.posts.create`.
    #[must_use]
    pub fn view_for(&self, name: &str) -> String {
        if self.0.config.view_path.is_empty() {
            name.to_owned()
        } else {
            format!("{}.{name}", self.0.config.view_path)
        }
    }

    /// Renders the component registered as `name` for the first time, with `params`, as
    /// `Livewire::mount()` does. It returns the component's HTML with its snapshot, ready to
    /// place in a page.
    ///
    /// # Errors
    ///
    /// Fails when no component is registered as `name`, or a hook or the render fails.
    pub async fn mount(&self, request: &Request, name: &str, params: Params) -> laravel::Result<String> {
        Ok(self.mount_component(request, name, params.0, None, None).await?.html)
    }

    pub(crate) fn definition(&self, name: &str) -> laravel::Result<&Definition> {
        self.0
            .components
            .get(name)
            .ok_or_else(|| laravel::Error::from(ComponentNotFound { name: name.to_owned() }))
    }
}

/// The [`LivewireManager`] of the application handling the current request.
///
/// # Errors
///
/// Fails when the application didn't register the [`Livewire`](crate::Livewire) provider.
pub async fn manager() -> laravel::Result<LivewireManager> {
    let manager = laravel::resolve::<LivewireManager>().await?;
    Ok(LivewireManager::clone(&manager))
}

/// No component is registered under a name.
#[derive(Debug, Clone, PartialEq, Eq, laravel::errors::Status)]
#[status(404)]
pub struct ComponentNotFound {
    /// The name.
    pub name: String,
}

impl fmt::Display for ComponentNotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "livewire: unable to find component: [{}]", self.name)
    }
}

impl std::error::Error for ComponentNotFound {}

/// A call of an action the component doesn't have, or of a method the browser may not call.
#[derive(Debug, Clone, PartialEq, Eq, laravel::errors::Status)]
#[status(500)]
pub struct MethodNotFound {
    /// The method.
    pub method: String,
    /// The component.
    pub component: String,
}

impl fmt::Display for MethodNotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "livewire: unable to call component method. Public method [{}] not found on component: [{}]",
            self.method, self.component
        )
    }
}

impl std::error::Error for MethodNotFound {}

/// An update or `$set` of a property the component doesn't have.
#[derive(Debug, Clone, PartialEq, Eq, laravel::errors::Status)]
#[status(500)]
pub struct PropertyNotFound {
    /// The property.
    pub property: String,
    /// The component.
    pub component: String,
}

impl fmt::Display for PropertyNotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "livewire: property [${}] not found on component: [{}]",
            self.property, self.component
        )
    }
}

impl std::error::Error for PropertyNotFound {}

/// An update of a locked property, which the browser may not change.
#[derive(Debug, Clone, PartialEq, Eq, laravel::errors::Status)]
#[status(500)]
pub struct LockedProperty {
    /// The property.
    pub property: String,
}

impl fmt::Display for LockedProperty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "livewire: cannot update locked property: [{}]", self.property)
    }
}

impl std::error::Error for LockedProperty {}

/// An event dispatched to a component that doesn't listen for it.
#[derive(Debug, Clone, PartialEq, Eq, laravel::errors::Status)]
#[status(500)]
pub struct EventHandlerNotFound {
    /// The event.
    pub event: String,
    /// The component.
    pub component: String,
}

impl fmt::Display for EventHandlerNotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "livewire: unable to find an event handler for [{}] on component: [{}]",
            self.event, self.component
        )
    }
}

impl std::error::Error for EventHandlerNotFound {}
