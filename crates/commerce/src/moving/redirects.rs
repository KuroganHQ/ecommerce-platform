use std::collections::HashMap;

use super::record::Redirect;

pub struct Ordered {
    pub targets_first: Vec<Redirect>,
    pub circles: Vec<Redirect>,
}

#[derive(Clone, Copy)]
enum Leads {
    Somewhere { steps: usize },
    InACircle,
}

pub fn in_order(redirects: Vec<Redirect>) -> Ordered {
    let key = |path: &str| crate::redirects::normalize_path(path);
    let by_from: HashMap<String, usize> = redirects
        .iter()
        .enumerate()
        .rev()
        .map(|(i, r)| (key(&r.from), i))
        .collect();
    let mut leads: Vec<Option<Leads>> = vec![None; redirects.len()];
    for start in 0..redirects.len() {
        let mut path = Vec::new();
        let mut at = Some(start);
        let mut end = loop {
            let Some(i) = at else {
                break Leads::Somewhere { steps: 0 };
            };
            if let Some(known) = leads[i] {
                break known;
            }
            if path.contains(&i) {
                break Leads::InACircle;
            }
            path.push(i);
            at = by_from.get(&key(&redirects[i].to)).copied();
        };
        for i in path.into_iter().rev() {
            if let Leads::Somewhere { steps } = &mut end {
                *steps += 1;
            }
            leads[i] = Some(end);
        }
    }
    let mut sorted: Vec<(usize, Redirect)> = Vec::new();
    let mut circles = Vec::new();
    for (redirect, leads) in redirects.into_iter().zip(leads) {
        match leads {
            Some(Leads::Somewhere { steps }) => sorted.push((steps, redirect)),
            _ => circles.push(redirect),
        }
    }
    sorted.sort_by_key(|(steps, _)| *steps);
    Ordered {
        targets_first: sorted.into_iter().map(|(_, r)| r).collect(),
        circles,
    }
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
        let ordered = in_order(vec![
            r("/a/", "/b/"),
            r("/b", "/c/"),
            r("/c/", "/hrnek/"),
            r("/x/", "/y/"),
            r("/y/", "/x/"),
            r("/z/", "/x/"),
            r("/s/", "/s/"),
        ]);
        let from: Vec<&str> = ordered
            .targets_first
            .iter()
            .map(|r| r.from.as_str())
            .collect();
        assert_eq!(from, ["/c/", "/b", "/a/"]);
        let from: Vec<&str> = ordered.circles.iter().map(|r| r.from.as_str()).collect();
        assert_eq!(from, ["/x/", "/y/", "/z/", "/s/"]);
    }
}
