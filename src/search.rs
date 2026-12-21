//! Fuzzy search: Levenshtein distance between a typed word and its best place in a text.

/// Typos allowed in a word; short words would match nearly everything, so they get none.
fn typos(chars: usize) -> usize {
    match chars {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    }
}

/// Fewest edits that turn `word` into some part of `text`. This is Levenshtein's table
/// with a free start and end, so a long name costs nothing extra. `column` is scratch space.
fn distance(word: &[char], text: &str, column: &mut Vec<usize>) -> usize {
    column.clear();
    column.extend(0..=word.len());
    let mut best = word.len();
    for c in text.chars() {
        let mut diagonal = 0; // the match may start at any character
        for (i, w) in word.iter().enumerate() {
            let substitute = diagonal + usize::from(*w != c);
            diagonal = column[i + 1];
            column[i + 1] = substitute.min(diagonal + 1).min(column[i] + 1);
        }
        best = best.min(column[word.len()]);
    }
    best
}

/// A search text, prepared once per search instead of once per session.
pub struct Query(Vec<(String, Vec<char>)>);

impl Query {
    /// `None` when there is nothing to search for.
    pub fn new(text: &str) -> Option<Query> {
        let words: Vec<_> = text
            .to_lowercase()
            .split_whitespace()
            .map(|w| (w.to_string(), w.chars().collect()))
            .collect();
        (!words.is_empty()).then_some(Query(words))
    }

    /// How far off the session is, 0 being best; `None` when a word is found nowhere.
    /// The same hit counts more in the name than in the rest (tags, group, description).
    pub fn score(&self, name: &str, rest: &str) -> Option<usize> {
        let (name, rest) = (name.to_lowercase(), rest.to_lowercase());
        let mut column = Vec::new();
        let mut total = 0;
        for (word, chars) in &self.0 {
            let allowed = typos(chars.len());
            total += if name.contains(word) {
                0
            } else if rest.contains(word) {
                1
            } else if allowed == 0 {
                return None;
            } else {
                let in_name = 2 * distance(chars, &name, &mut column);
                let in_rest = 2 * distance(chars, &rest, &mut column) + 1;
                Some(in_name.min(in_rest)).filter(|d| d / 2 <= allowed)?
            };
        }
        Some(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, name: &str, rest: &str) -> Option<usize> {
        Query::new(query).unwrap().score(name, rest)
    }

    #[test]
    fn levenshtein_finds_the_best_part_of_the_text() {
        let d = |w: &str, t: &str| distance(&w.chars().collect::<Vec<_>>(), t, &mut Vec::new());
        assert_eq!(d("overlay", "stream overlay fix"), 0);
        assert_eq!(d("overly", "stream overlay fix"), 1); // one missing
        assert_eq!(d("ovexlay", "stream overlay fix"), 1); // one wrong
        assert_eq!(d("kitten", "sitting"), 2);
        assert_eq!(d("abc", ""), 3);
    }

    #[test]
    fn scores_exact_before_typos_and_names_before_the_rest() {
        assert_eq!(score("OVERLAY", "Stream overlay", ""), Some(0));
        assert_eq!(score("overlay", "x", "tag overlay"), Some(1));
        assert_eq!(score("overly", "Stream overlay", ""), Some(2));
        assert_eq!(score("fix stream", "Stream overlay", "fix"), Some(1));
        assert_eq!(score("stream zebra", "Stream overlay", ""), None);
        assert_eq!(score("fxi", "fix", ""), None); // too short for typos
        assert!(Query::new("  ").is_none());
    }

    /// `cargo test --release search_speed -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn search_speed() {
        let query = Query::new("overly strem").unwrap();
        let name = "a rather long session name about the stream overlay";
        let rest = "some tags\nWork/Sub/Group\na one-line description of what this is for";
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(query.score(name, rest));
        }
        println!("1000 sessions: {:?}", start.elapsed());
    }
}
