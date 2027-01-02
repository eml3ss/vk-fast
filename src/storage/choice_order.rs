//! The user's order of a fixed set of choices, such as the lyrics sources:
//! each is there exactly once, whatever a file says.
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

/// `listed` without repeats, then the choices of `all` it does not name: ones
/// this version knows and the saved order does not.
pub fn complete<T: Copy + PartialEq, const N: usize>(
    listed: impl IntoIterator<Item = T>,
    all: [T; N],
) -> [T; N] {
    let mut order = Vec::with_capacity(N);
    for choice in listed.into_iter().chain(all) {
        if !order.contains(&choice) {
            order.push(choice);
        }
    }
    order.try_into().unwrap_or(all)
}

/// A saved order; names this version does not know are left out.
pub fn read<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    let names = serde_json::Value::deserialize(deserializer)?;
    let names = names.as_array().into_iter().flatten();
    Ok(names
        .filter_map(|name| serde_json::from_value(name.clone()).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_order_keeps_each_choice_once_and_adds_the_ones_it_lacks() {
        let all = ['a', 'b', 'c'];
        assert_eq!(super::complete([], all), all);
        assert_eq!(super::complete(['c', 'a', 'c'], all), ['c', 'a', 'b']);
        let mut saved = serde_json::Deserializer::from_str(r#"["c", "unknown", 7, "a"]"#);
        let listed: Vec<char> = super::read(&mut saved).unwrap();
        assert_eq!(super::complete(listed, all), ['c', 'a', 'b']);
    }
}
