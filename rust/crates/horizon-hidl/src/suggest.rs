//! "Did you mean" for names that were spelt wrong.

/// ` Did you mean x?` for the known name closest to `name` (a distance of 1 for short names, 2 for longer ones), or an
/// empty text when nothing is close.
pub(crate) fn nearest<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> String {
    let most = if name.chars().count() <= 4 { 1 } else { 2 };
    let mut best: Option<&str> = None;
    let mut closest = usize::MAX;
    for candidate in known {
        if candidate == name || candidate.chars().count().abs_diff(name.chars().count()) > most {
            continue;
        }
        let distance = distance(name, candidate);
        if distance <= most && distance < closest {
            closest = distance;
            best = Some(candidate);
        }
    }
    best.map_or_else(String::new, |b| format!(" Did you mean {b}?"))
}

/// `a, b and c`
pub(crate) fn listed(names: &[&str]) -> String {
    match names {
        [] => "nothing".to_string(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        current[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            current[j] = (current[j - 1] + 1)
                .min(previous[j] + 1)
                .min(previous[j - 1] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}
