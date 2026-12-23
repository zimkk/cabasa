//! Checks a value against a JSON Schema before any tool sees it.
//!
//! It knows `type`, `enum`, `const`, `properties`, `required`, `additionalProperties`, `items`, `minItems`,
//! `maxItems`, `minimum`, `maximum`, `minLength`, `maxLength`, `anyOf` and `allOf`. It ignores other keywords,
//! so a tool has to check those itself.

use crate::json::Json;

/// `Err` says what is wrong, in words that a model can act on.
pub fn check(schema: &Json, value: &Json) -> Result<(), String> {
    check_at(schema, value, "input", 0)
}

fn type_name(value: &Json) -> &'static str {
    match value {
        Json::Null => "null",
        Json::Bool(_) => "boolean",
        Json::Int(_) => "integer",
        Json::Float(_) => "number",
        Json::Str(_) => "string",
        Json::Array(_) => "array",
        Json::Object(_) => "object",
    }
}

fn has_type(value: &Json, name: &str) -> bool {
    let own = type_name(value);
    if own == name || (name == "number" && own == "integer") {
        return true;
    }
    if let Json::Float(number) = value {
        return name == "integer" && number.fract() == 0.0;
    }
    false
}

fn check_at(schema: &Json, value: &Json, path: &str, depth: usize) -> Result<(), String> {
    if depth > 64 {
        return Err(format!("{}: the schema nests too deeply", path));
    }
    if let Json::Bool(accepts) = schema {
        return if *accepts { Ok(()) } else { Err(format!("{}: nothing is allowed here", path)) };
    }

    match schema.get("type") {
        Some(Json::Str(name)) => {
            if !has_type(value, name) {
                return Err(format!("{}: expected {}, found {}", path, name, type_name(value)));
            }
        }
        Some(Json::Array(names)) => {
            let mut fits = false;
            for name in names.iter() {
                fits = fits || has_type(value, name.as_str().unwrap_or(""));
            }
            if !fits {
                return Err(format!("{}: {} is not one of the allowed types", path, type_name(value)));
            }
        }
        _ => {}
    }
    if let Some(Json::Array(choices)) = schema.get("enum") {
        if !choices.contains(value) {
            return Err(format!("{}: expected one of {}", path, Json::Array(choices.clone())));
        }
    }
    if let Some(only) = schema.get("const") {
        if only != value {
            return Err(format!("{}: expected {}", path, only));
        }
    }
    if let Some(Json::Array(all)) = schema.get("allOf") {
        for one in all.iter() {
            check_at(one, value, path, depth + 1)?;
        }
    }
    if let Some(Json::Array(any)) = schema.get("anyOf") {
        let mut fits = false;
        for one in any.iter() {
            fits = fits || check_at(one, value, path, depth + 1).is_ok();
        }
        if !fits {
            return Err(format!("{}: fits none of the allowed forms", path));
        }
    }

    match value {
        Json::Object(fields) => check_fields(schema, value, fields, path, depth),
        Json::Array(items) => {
            check_range(schema, items.len() as f64, "minItems", "maxItems", path, "items")?;
            if let Some(each) = schema.get("items") {
                for (i, item) in items.iter().enumerate() {
                    check_at(each, item, &format!("{}[{}]", path, i), depth + 1)?;
                }
            }
            Ok(())
        }
        Json::Str(text) => {
            check_range(schema, text.chars().count() as f64, "minLength", "maxLength", path, "characters")
        }
        Json::Int(number) => check_range(schema, *number as f64, "minimum", "maximum", path, "as its value"),
        Json::Float(number) => check_range(schema, *number, "minimum", "maximum", path, "as its value"),
        _ => Ok(()),
    }
}

fn check_range(schema: &Json, size: f64, low: &str, high: &str, path: &str, what: &str) -> Result<(), String> {
    if let Some(limit) = schema.get(low).and_then(|limit| limit.as_f64()) {
        if size < limit {
            return Err(format!("{}: needs at least {} {}", path, limit, what));
        }
    }
    if let Some(limit) = schema.get(high).and_then(|limit| limit.as_f64()) {
        if size > limit {
            return Err(format!("{}: allows at most {} {}", path, limit, what));
        }
    }
    Ok(())
}

fn check_fields(
    schema: &Json,
    value: &Json,
    fields: &Vec<(String, Json)>,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    if let Some(Json::Array(names)) = schema.get("required") {
        for name in names.iter() {
            let name = name.as_str().unwrap_or("");
            if value.get(name).is_none() {
                return Err(format!("{}: the field `{}` is missing", path, name));
            }
        }
    }
    let known = schema.get("properties");
    for (name, field) in fields.iter() {
        let inner = format!("{}.{}", path, name);
        if let Some(rule) = known.and_then(|known| known.get(name)) {
            check_at(rule, field, &inner, depth + 1)?;
            continue;
        }
        match schema.get("additionalProperties") {
            Some(Json::Bool(false)) => return Err(format!("{}: there is no such field", inner)),
            Some(rule) => check_at(rule, field, &inner, depth + 1)?,
            None => {}
        }
    }
    Ok(())
}
