//! The old shop's own redirects in an order in which every target exists before it is needed.

use std::collections::HashMap;

use super::record::Redirect;

/// Targets come first, so the writer can follow a chain with one look. Returns the sorted
/// redirects and those that only lead to each other.
pub fn in_order(redirects: Vec<Redirect>) -> (Vec<Redirect>, Vec<Redirect>) {
    let key = |path: &str| crate::redirects::normalize_path(path);
    let by_from: HashMap<String, usize> = redirects
        .iter()
        .enumerate()
        .rev()
        .map(|(i, r)| (key(&r.from), i))
        .collect();
    // `None`: not looked at, `Some(None)`: leads into a circle, `Some(Some(n))`: n steps to go.
    let mut steps: Vec<Option<Option<usize>>> = vec![None; redirects.len()];
    for start in 0..redirects.len() {
        let mut path = Vec::new();
        let mut at = Some(start);
        let end = loop {
            match at {
                None => break Some(0),
                Some(i) if steps[i].is_some() => {
                    break steps[i].flatten().map(|n| n + 1);
                }
                Some(i) if path.contains(&i) => break None,
                Some(i) => {
                    path.push(i);
                    at = by_from.get(&key(&redirects[i].to)).copied();
                }
            }
        };
        for (n, i) in path.into_iter().rev().enumerate() {
            steps[i] = Some(end.map(|e| e + n));
        }
    }
    let mut sorted: Vec<(usize, Redirect)> = Vec::new();
    let mut circles = Vec::new();
    for (redirect, steps) in redirects.into_iter().zip(steps) {
        match steps.flatten() {
            Some(n) => sorted.push((n, redirect)),
            None => circles.push(redirect),
        }
    }
    sorted.sort_by_key(|(n, _)| *n);
    (sorted.into_iter().map(|(_, r)| r).collect(), circles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(from: &str, to: &str) -> Redirect {
        Redirect {
            from: from.into(),
            to: to.into(),
        }
    }

    #[test]
    fn targets_come_first_and_circles_are_left_out() {
        let (sorted, circles) = in_order(vec![
            r("/a/", "/b/"),
            r("/b", "/c/"),
            r("/c/", "/hrnek/"),
            r("/x/", "/y/"),
            r("/y/", "/x/"),
            r("/z/", "/x/"),
            r("/s/", "/s/"),
        ]);
        let from: Vec<&str> = sorted.iter().map(|r| r.from.as_str()).collect();
        assert_eq!(from, ["/c/", "/b", "/a/"]);
        let from: Vec<&str> = circles.iter().map(|r| r.from.as_str()).collect();
        assert_eq!(from, ["/x/", "/y/", "/z/", "/s/"]);
    }
}
