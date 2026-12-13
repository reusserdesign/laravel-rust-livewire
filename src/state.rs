//! Moving a component's state between its struct, the snapshot, and the browser's updates.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value, json};

use crate::component::State;

/// The value the browser sends to remove a nested key, such as an item a `wire:model` list
/// dropped.
pub(crate) const REMOVAL: &str = "__rm__";

/// A value serialized to an object of properties.
pub(crate) fn plain_object(value: &impl Serialize) -> laravel::Result<Map<String, Value>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(other) => Err(laravel::Error::msg(format!(
            "livewire: a component's state must serialize to an object, not {}",
            kind(&other)
        ))),
        Err(error) => Err(laravel::Error::msg(format!(
            "livewire: the state can't be serialized: {error}"
        ))),
    }
}

/// Deserializes a component's state.
pub(crate) fn decode_state<T: DeserializeOwned>(state: State) -> laravel::Result<T> {
    serde_json::from_value::<T>(Value::Object(state)).map_err(|error| {
        laravel::Error::msg(format!(
            "livewire: the component's properties don't fit its type: {error}"
        ))
    })
}

/// Deserializes a value, trying text as a number, a boolean, or `null` when it doesn't fit.
pub(crate) fn decode_lenient<T: DeserializeOwned>(value: Value) -> Result<T, serde_json::Error> {
    match serde_json::from_value::<T>(value.clone()) {
        Ok(decoded) => Ok(decoded),
        Err(error) => {
            let Value::String(text) = &value else {
                return Err(error);
            };
            for candidate in text_candidates(text) {
                if let Ok(decoded) = serde_json::from_value::<T>(candidate) {
                    return Ok(decoded);
                }
            }
            Err(error)
        }
    }
}

/// What text from a form input may stand for: a number, a boolean, or nothing.
pub(crate) fn text_candidates(text: &str) -> Vec<Value> {
    let trimmed = text.trim();
    let mut candidates = Vec::new();
    if let Ok(integer) = trimmed.parse::<i64>() {
        candidates.push(json!(integer));
    }
    if let Ok(integer) = trimmed.parse::<u64>() {
        candidates.push(json!(integer));
    }
    if let Ok(float) = trimmed.parse::<f64>()
        && let Some(number) = Number::from_f64(float)
    {
        candidates.push(Value::Number(number));
    }
    match trimmed {
        "true" | "1" | "on" => candidates.push(Value::Bool(true)),
        "false" | "0" | "off" => candidates.push(Value::Bool(false)),
        "" => candidates.push(Value::Null),
        _ => {}
    }
    candidates
}

/// The wire form of a property's value: lists and objects become synthetic tuples, as
/// `[value, {"s": "arr"}]`, which livewire.js unwraps.
pub(crate) fn dehydrate(value: &Value) -> Value {
    match value {
        Value::Array(list) => json!([list.iter().map(dehydrate).collect::<Vec<_>>(), { "s": "arr" }]),
        Value::Object(map) => {
            let inner: Map<String, Value> = map.iter().map(|(key, value)| (key.clone(), dehydrate(value))).collect();
            json!([inner, { "s": "arr" }])
        }
        other => other.clone(),
    }
}

/// Whether a value is a synthetic tuple: `[value, {"s": key}]`.
pub(crate) fn is_tuple(value: &Value) -> bool {
    matches!(value, Value::Array(list) if list.len() == 2 && list[1].as_object().is_some_and(|meta| meta.contains_key("s")))
}

/// A value with every synthetic tuple in it replaced by its value.
pub(crate) fn strip(value: &Value) -> Value {
    let value = if is_tuple(value) { &value[0] } else { value };
    match value {
        Value::Array(list) => Value::Array(list.iter().map(strip).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(key, value)| (key.clone(), strip(value))).collect()),
        other => other.clone(),
    }
}

/// The value at a dotted path's segments below `value`.
pub(crate) fn get_path<'a>(value: &'a Value, segments: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for segment in segments {
        current = match current {
            Value::Object(map) => map.get(*segment)?,
            Value::Array(list) => list.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

/// Sets the value at a dotted path's segments below `target`, creating objects on the way. The
/// value `__rm__` removes the key instead, as livewire.js sends when a list drops an item.
pub(crate) fn set_path(target: &mut Value, segments: &[&str], value: Value) -> laravel::Result<()> {
    let Some((segment, rest)) = segments.split_first() else {
        *target = value;
        return Ok(());
    };
    let remove = rest.is_empty() && value.as_str() == Some(REMOVAL);
    if !matches!(target, Value::Object(_) | Value::Array(_)) {
        if remove {
            return Ok(());
        }
        *target = Value::Object(Map::new());
    }
    match target {
        Value::Object(map) => {
            if remove {
                map.shift_remove(*segment);
                return Ok(());
            }
            let child = map.entry((*segment).to_owned()).or_insert(Value::Null);
            set_path(child, rest, value)
        }
        Value::Array(list) => {
            let Ok(index) = segment.parse::<usize>() else {
                return Err(laravel::Error::msg(format!(
                    "livewire: `{segment}` is not a list index"
                )));
            };
            if remove {
                if index < list.len() {
                    list.remove(index);
                }
                return Ok(());
            }
            if index > list.len() + 1000 {
                return Err(laravel::Error::msg(format!(
                    "livewire: the list index {index} is too far past the end of the list"
                )));
            }
            while list.len() <= index {
                list.push(Value::Null);
            }
            set_path(&mut list[index], rest, value)
        }
        _ => unreachable!("the target was made an object or a list above"),
    }
}

/// A value's JSON kind, for messages.
pub(crate) const fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// `snake_case` for a property name in a hook's method name, such as `updated_first_name` for
/// `firstName`.
pub(crate) fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous_lower = false;
    for character in name.chars() {
        if character == '-' || character == '.' || character == ' ' {
            out.push('_');
            previous_lower = false;
        } else if character.is_uppercase() {
            if previous_lower {
                out.push('_');
            }
            out.extend(character.to_lowercase());
            previous_lower = false;
        } else {
            out.push(character);
            previous_lower = character.is_lowercase() || character.is_ascii_digit();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_objects_become_tuples_and_back() {
        let value = json!({ "tags": ["a", "b"], "meta": { "n": 1 }, "count": 3 });
        let wire = dehydrate(&value);
        assert_eq!(wire[0]["tags"], json!([["a", "b"], { "s": "arr" }]));
        assert_eq!(strip(&wire), value);
    }

    #[test]
    fn paths_set_nested_values_and_remove_them() {
        let mut value = json!({ "items": ["a", "b", "c"], "form": {} });
        set_path(&mut value, &["form", "title"], json!("Hi")).unwrap();
        set_path(&mut value, &["items", "1"], json!(REMOVAL)).unwrap();
        set_path(&mut value, &["items", "3"], json!("d")).unwrap();
        assert_eq!(
            value,
            json!({ "items": ["a", "c", null, "d"], "form": { "title": "Hi" } })
        );
        assert_eq!(get_path(&value, &["form", "title"]), Some(&json!("Hi")));
    }

    #[test]
    fn text_reads_as_numbers_and_booleans() {
        assert_eq!(decode_lenient::<i64>(json!("5")).unwrap(), 5);
        assert_eq!(decode_lenient::<f64>(json!("2.5")).unwrap(), 2.5);
        assert!(decode_lenient::<bool>(json!("true")).unwrap());
        assert_eq!(decode_lenient::<Option<i64>>(json!("")).unwrap(), None);
        assert!(decode_lenient::<i64>(json!("five")).is_err());
    }

    #[test]
    fn property_names_become_snake_case() {
        assert_eq!(snake("firstName"), "first_name");
        assert_eq!(snake("title"), "title");
        assert_eq!(snake("form.title"), "form_title");
    }
}
