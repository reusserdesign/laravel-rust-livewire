//! The component model: the [`Component`] trait that `#[livewire::component]` implements, the
//! [`Definition`] that registers a component under a name, and what a component's methods receive.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use laravel::http::Request;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::render::Render;
use crate::wire::Wire;

/// A boxed future, as the type-erased component calls return.
pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A component's properties, by their wire names.
pub type State = Map<String, Value>;

/// The properties of a component's struct, as `#[derive(livewire::Properties)]` declares them.
///
/// Mark a field `#[locked]` to keep the browser from changing it, as `#[Locked]` does:
///
/// ```
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Default, Serialize, Deserialize, livewire::Properties)]
/// pub struct EditPost {
///     #[locked]
///     pub id: i64,
///     pub title: String,
/// }
///
/// assert_eq!(<EditPost as livewire::Properties>::LOCKED, ["id"]);
/// ```
pub trait Properties {
    /// The wire names of the locked properties.
    const LOCKED: &'static [&'static str] = &[];

    /// Replaces the properties with `state`, keeping the fields that aren't properties, such as
    /// `#[serde(skip)]` fields a `boot` hook set, as PHP keeps protected properties through a
    /// request. The derive assigns each property; without it, the whole value is replaced.
    ///
    /// # Errors
    ///
    /// Fails when `state` doesn't fit the properties.
    fn restore_properties(&mut self, state: State) -> laravel::Result<()>
    where
        Self: DeserializeOwned + Sized,
    {
        *self = crate::state::decode_state(state)?;
        Ok(())
    }
}

/// A Livewire component. `#[livewire::component]` implements it for a struct's `impl` block;
/// packages that keep a component's state elsewhere, such as Volt's functional components,
/// implement it themselves.
///
/// A component's properties are its state, as serde serializes it: every key of the object it
/// serializes to is a property the browser sees and may change with `wire:model`. Fields marked
/// `#[serde(skip)]` aren't properties, and start from their default on every request, as
/// protected properties do in PHP.
///
/// Every method but [`state`](Self::state) and [`restore`](Self::restore) has a default, so an
/// implementation adds only what it needs.
pub trait Component: Send + Sync + 'static {
    /// The component's properties, as the browser sees them.
    ///
    /// # Errors
    ///
    /// Fails when the state doesn't serialize to an object.
    fn state(&self) -> laravel::Result<State>;

    /// Replaces the component's properties with `state`, which the browser may have changed.
    ///
    /// # Errors
    ///
    /// Fails when `state` doesn't fit the component's properties, such as text for a number.
    fn restore(&mut self, state: State) -> laravel::Result<()>;

    /// The wire names of the properties the browser may not change.
    fn locked(&self) -> Vec<String> {
        Vec::new()
    }

    /// The browser events the component listens for, and the action each one calls, as `#[On]`
    /// and `$listeners` declare them.
    fn listeners(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Whether the component renders a placeholder first and loads when it's visible, as
    /// `#[Lazy]`.
    fn lazy(&self) -> Lazy {
        Lazy::No
    }

    /// The layout a full-page component renders inside, as `#[Layout]`.
    fn layout(&self) -> Option<String> {
        None
    }

    /// A full-page component's title, as `#[Title]`.
    fn title(&self) -> Option<String> {
        None
    }

    /// Whether calling `method` leaves the browser's HTML as it is, as `#[Renderless]`.
    fn renderless(&self, method: &str) -> bool {
        let _ = method;
        false
    }

    /// Calls the action named `method`, with the browser's arguments in `cx.args`.
    fn call<'a>(
        &'a mut self,
        method: &'a str,
        cx: Invocation<'a>,
    ) -> impl Future<Output = laravel::Result<Called>> + Send + 'a {
        let _ = (method, cx);
        async { Ok(Called::NotFound) }
    }

    /// Runs the lifecycle hook named `hook`, such as `mount` or `updated_title`, and returns
    /// whether the component has it.
    fn hook<'a>(
        &'a mut self,
        hook: &'a str,
        cx: Invocation<'a>,
    ) -> impl Future<Output = laravel::Result<bool>> + Send + 'a {
        let _ = (hook, cx);
        async { Ok(false) }
    }

    /// The computed values the component's view reads, by name, as `#[Computed]`.
    fn computed<'a>(&'a mut self, cx: Invocation<'a>) -> impl Future<Output = laravel::Result<State>> + Send + 'a {
        let _ = cx;
        async { Ok(State::new()) }
    }

    /// What the component renders. [`Render::Default`] renders the view named after the
    /// component.
    fn render<'a>(&'a mut self, cx: Invocation<'a>) -> impl Future<Output = laravel::Result<Render>> + Send + 'a {
        let _ = cx;
        async { Ok(Render::Default) }
    }

    /// The placeholder a lazy component renders until it loads, or `None` for the configured one.
    fn placeholder<'a>(
        &'a mut self,
        cx: Invocation<'a>,
    ) -> impl Future<Output = laravel::Result<Option<Render>>> + Send + 'a {
        let _ = cx;
        async { Ok(None) }
    }
}

/// Whether a component is lazy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lazy {
    /// It renders right away.
    #[default]
    No,
    /// It renders a placeholder, and loads when the placeholder scrolls into view.
    OnVisible,
    /// It renders a placeholder, and loads as soon as the page does.
    OnLoad,
}

impl Lazy {
    #[doc(hidden)]
    #[must_use]
    pub const fn from_flags(lazy: bool, on_load: bool) -> Self {
        match (lazy, on_load) {
            (false, _) => Self::No,
            (true, false) => Self::OnVisible,
            (true, true) => Self::OnLoad,
        }
    }
}

/// What a call of an action did.
#[derive(Debug, Clone, PartialEq)]
pub enum Called {
    /// The component has no such action.
    NotFound,
    /// The action ran and returned this value, which the browser receives as its result.
    Returned(Value),
}

/// The arguments of a call: in order, as the browser passes them to an action, or by name, as
/// mount parameters and named event parameters arrive.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Args {
    /// No arguments.
    #[default]
    None,
    /// Arguments in order.
    Positional(Vec<Value>),
    /// Arguments by name.
    Named(Map<String, Value>),
}

impl Args {
    /// The argument at `index`, or the one named `name`.
    #[must_use]
    pub fn get(&self, index: usize, name: &str) -> Option<&Value> {
        match self {
            Self::None => None,
            Self::Positional(values) => values.get(index),
            Self::Named(values) => values.get(name),
        }
    }

    /// Deserializes the argument at `index`, or the one named `name`, as an action's parameter.
    /// A missing argument is `null`, which an `Option` receives as `None`.
    ///
    /// # Errors
    ///
    /// Fails when the argument doesn't fit `T`.
    pub fn decode<T: DeserializeOwned>(&self, index: usize, name: &str) -> laravel::Result<T> {
        crate::__private::arg(self, index, name, false)
    }

    /// How many arguments there are.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Positional(values) => values.len(),
            Self::Named(values) => values.len(),
        }
    }

    /// Whether there are no arguments.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What a component's action or hook receives besides the component itself: its [`Wire`], the
/// request, the call's arguments, and for the `exception` hook, the error.
pub struct Invocation<'a> {
    /// The component's identity and the effects it queues, such as events and redirects.
    pub wire: &'a mut Wire,
    /// The request the component is handling: the page request while it mounts, and the update
    /// request afterwards.
    pub request: &'a Request,
    /// The call's arguments.
    pub args: Args,
    /// The error the `exception` hook handles.
    pub error: Option<&'a laravel::Error>,
}

impl fmt::Debug for Invocation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invocation")
            .field("component", &self.wire.name())
            .field("args", &self.args)
            .finish_non_exhaustive()
    }
}

/// Mount parameters, by name: from a view's `livewire("name", ...)`, a route's parameters, or a
/// test. A `mount` hook receives them by parameter name, or all of them as `Params`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Params(pub Map<String, Value>);

impl Params {
    /// No parameters.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a parameter.
    ///
    /// # Panics
    ///
    /// Panics when the value doesn't serialize to JSON.
    #[must_use]
    #[track_caller]
    pub fn with(mut self, key: impl Into<String>, value: impl serde::Serialize) -> Self {
        let value = serde_json::to_value(value).expect("mount parameters serialize to JSON");
        self.0.insert(key.into(), value);
        self
    }

    /// Whether the parameter `key` was given.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// The parameter `key`, deserialized, or `None` when it's missing or doesn't fit `T`. Text
    /// that holds a number reads as a number, as route parameters arrive.
    #[must_use]
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let value = self.0.get(key)?;
        crate::state::decode_lenient(value.clone()).ok()
    }

    /// The parameter `key` as text, or `""`.
    #[must_use]
    pub fn string(&self, key: &str) -> String {
        match self.0.get(key) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        }
    }

    /// The parameter `key` as a whole number, or `0`.
    #[must_use]
    pub fn int(&self, key: &str) -> i64 {
        self.get(key).unwrap_or_default()
    }

    /// The parameter `key` as a boolean: `true`, `"1"`, `"true"`, and `"on"` are true.
    #[must_use]
    pub fn bool(&self, key: &str) -> bool {
        match self.0.get(key) {
            Some(Value::Bool(flag)) => *flag,
            Some(Value::String(text)) => matches!(text.as_str(), "1" | "true" | "on" | "yes"),
            Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
            _ => false,
        }
    }

    /// The parameters as a JSON object.
    #[must_use]
    pub const fn as_map(&self) -> &Map<String, Value> {
        &self.0
    }
}

impl From<Map<String, Value>> for Params {
    fn from(map: Map<String, Value>) -> Self {
        Self(map)
    }
}

/// A component registered under a name. Build one with [`define`] or [`define_with`]; packages
/// such as Volt build their own with [`Definition::new`].
#[derive(Clone)]
pub struct Definition {
    pub(crate) name: String,
    pub(crate) new: Arc<dyn Fn() -> Box<dyn DynComponent> + Send + Sync>,
}

impl Definition {
    /// A definition that builds each instance with `new`. Livewire calls it for every mount and
    /// every update, so it must not share mutable state between calls.
    pub fn new<C: Component>(name: impl Into<String>, new: impl Fn() -> C + Send + Sync + 'static) -> Self {
        Self {
            name: name.into(),
            new: Arc::new(move || Box::new(new()) as Box<dyn DynComponent>),
        }
    }

    /// The component's name, such as `counter` or `posts.create`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Debug for Definition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Definition")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The definition of component type `C` under `name`. Each instance starts as `C::default()`;
/// give properties their first values in `mount`, or use [`define_with`].
///
/// ```ignore
/// livewire::define::<Counter>("counter")
/// ```
pub fn define<C: Component + Default>(name: impl Into<String>) -> Definition {
    Definition::new(name, C::default)
}

/// The definition of a component that `new` builds, such as one whose properties start with
/// values other than their defaults.
pub fn define_with<C: Component>(name: impl Into<String>, new: impl Fn() -> C + Send + Sync + 'static) -> Definition {
    Definition::new(name, new)
}

/// A component behind a pointer: [`Component`] with its futures boxed.
pub(crate) trait DynComponent: Send + Sync {
    fn state(&self) -> laravel::Result<State>;
    fn restore(&mut self, state: State) -> laravel::Result<()>;
    fn locked(&self) -> Vec<String>;
    fn listeners(&self) -> Vec<(String, String)>;
    fn lazy(&self) -> Lazy;
    fn layout(&self) -> Option<String>;
    fn title(&self) -> Option<String>;
    fn renderless(&self, method: &str) -> bool;
    fn call<'a>(&'a mut self, method: &'a str, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<Called>>;
    fn hook<'a>(&'a mut self, hook: &'a str, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<bool>>;
    fn computed<'a>(&'a mut self, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<State>>;
    fn render<'a>(&'a mut self, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<Render>>;
    fn placeholder<'a>(&'a mut self, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<Option<Render>>>;
}

impl<C: Component> DynComponent for C {
    fn state(&self) -> laravel::Result<State> {
        Component::state(self)
    }

    fn restore(&mut self, state: State) -> laravel::Result<()> {
        Component::restore(self, state)
    }

    fn locked(&self) -> Vec<String> {
        Component::locked(self)
    }

    fn listeners(&self) -> Vec<(String, String)> {
        Component::listeners(self)
    }

    fn lazy(&self) -> Lazy {
        Component::lazy(self)
    }

    fn layout(&self) -> Option<String> {
        Component::layout(self)
    }

    fn title(&self) -> Option<String> {
        Component::title(self)
    }

    fn renderless(&self, method: &str) -> bool {
        Component::renderless(self, method)
    }

    fn call<'a>(&'a mut self, method: &'a str, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<Called>> {
        Box::pin(Component::call(self, method, cx))
    }

    fn hook<'a>(&'a mut self, hook: &'a str, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<bool>> {
        Box::pin(Component::hook(self, hook, cx))
    }

    fn computed<'a>(&'a mut self, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<State>> {
        Box::pin(Component::computed(self, cx))
    }

    fn render<'a>(&'a mut self, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<Render>> {
        Box::pin(Component::render(self, cx))
    }

    fn placeholder<'a>(&'a mut self, cx: Invocation<'a>) -> BoxFuture<'a, laravel::Result<Option<Render>>> {
        Box::pin(Component::placeholder(self, cx))
    }
}
