//! Fuzzy matching for the command palette: a query matches a candidate when
//! its characters appear in order, and scores higher the more they sit at
//! word starts and next to each other.

/// A match: how good it is, and which characters of the candidate it used
/// (char indices, ascending), for highlighting.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub score: i32,
    pub at: Vec<usize>,
}

const START: i32 = 24;
const WORD: i32 = 16;
const RUN: i32 = 20;
const HIT: i32 = 4;
/// Cost of each candidate character skipped between two hits.
const GAP: i32 = 2;

/// Match `query` against `text`, ignoring case and the spaces in the query.
/// `None` when the query's characters don't appear in order. An empty query
/// matches everything with score 0.
pub fn matches(query: &str, text: &str) -> Option<Match> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            at: vec![],
        });
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    if q.len() > lower.len() {
        return None;
    }

    // best[i][j]: the best score of matching q[..=i] with q[i] placed at
    // text position j; from[i][j]: where q[i - 1] sat in that match. Names
    // are short, so the quadratic scan over earlier positions is cheap.
    const NONE: i32 = i32::MIN / 2;
    let n = lower.len();
    let mut prev = vec![NONE; n];
    let mut from: Vec<Vec<usize>> = Vec::with_capacity(q.len());
    for (i, &qc) in q.iter().enumerate() {
        let mut cur = vec![NONE; n];
        let mut back = vec![usize::MAX; n];
        for j in i..n {
            if lower[j] != qc {
                continue;
            }
            let bonus = HIT + boundary_bonus(&chars, j);
            if i == 0 {
                // Earlier is a little better, all else equal.
                cur[j] = bonus - (j as i32).min(8);
                continue;
            }
            for k in (i - 1)..j {
                if prev[k] == NONE {
                    continue;
                }
                let link = if k + 1 == j {
                    RUN
                } else {
                    -GAP * (j - k - 1).min(8) as i32
                };
                let total = prev[k] + link + bonus;
                if total > cur[j] {
                    cur[j] = total;
                    back[j] = k;
                }
            }
        }
        from.push(back);
        prev = cur;
    }

    let (end, &score) = prev
        .iter()
        .enumerate()
        .filter(|(_, s)| **s > NONE)
        .max_by_key(|(j, s)| (**s, std::cmp::Reverse(*j)))?;
    let mut at = vec![0; q.len()];
    let mut j = end;
    for i in (0..q.len()).rev() {
        at[i] = j;
        if i > 0 {
            j = from[i][j];
        }
    }
    Some(Match { score, at })
}

/// Extra credit for a hit at the start of the text or of a word.
fn boundary_bonus(chars: &[char], j: usize) -> i32 {
    if j == 0 {
        return START;
    }
    let (before, here) = (chars[j - 1], chars[j]);
    if !before.is_alphanumeric() && here.is_alphanumeric() {
        WORD
    } else if before.is_lowercase() && here.is_uppercase() {
        WORD / 2
    } else if before.is_alphabetic() != here.is_alphabetic() && here.is_alphanumeric() {
        // "Base64": the digits start a part of the name.
        WORD / 2
    } else {
        0
    }
}

/// Whether every word of `query` appears somewhere in `text`, ignoring case.
/// For long prose (descriptions), where a subsequence match means nothing.
pub fn contains_words(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    let mut any = false;
    for word in query.split_whitespace() {
        any = true;
        if !text.contains(&word.to_lowercase()) {
            return false;
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(q: &str, t: &str) -> i32 {
        matches(q, t).map_or(i32::MIN, |m| m.score)
    }

    #[test]
    fn needs_the_characters_in_order() {
        assert!(matches("b64", "To Base64").is_some());
        assert!(matches("46b", "To Base64").is_none());
        assert!(matches("hexx", "To Hex").is_none());
        assert!(matches("", "anything").is_some());
        assert!(matches("abc", "ab").is_none());
    }

    #[test]
    fn ignores_case_and_query_spaces() {
        assert_eq!(
            matches("TOHEX", "To Hex").unwrap().at,
            matches("to hex", "To Hex").unwrap().at
        );
        assert_eq!(matches("to hex", "To Hex").unwrap().at, [0, 1, 3, 4, 5]);
    }

    #[test]
    fn reports_the_matched_characters() {
        assert_eq!(matches("fb", "From Base64").unwrap().at, [0, 5]);
        assert_eq!(matches("b64", "To Base64").unwrap().at, [3, 7, 8]);
    }

    #[test]
    fn prefers_word_starts_to_scattered_letters() {
        // "fb" is the initials of From Base64 but only loose letters here.
        assert!(score("fb", "From Base64") > score("fb", "Offset checker b"));
        assert!(score("hex", "To Hex") > score("hex", "The next example"));
    }

    #[test]
    fn prefers_a_run_to_a_gapped_match() {
        assert!(score("base", "To Base64") > score("base", "Bit shift a set e"));
        let m = matches("ase", "xaxsxe base").unwrap();
        assert_eq!(m.at, [8, 9, 10], "the run in \"base\" wins: {m:?}");
    }

    #[test]
    fn prefers_a_prefix() {
        assert!(score("to", "To Hex") > score("to", "From Octal"));
        assert!(score("url", "URL Decode") > score("url", "Parse URL"));
    }

    #[test]
    fn finds_words_in_prose() {
        assert!(contains_words(
            "binary text",
            "Encodes binary data as text."
        ));
        assert!(!contains_words(
            "binary audio",
            "Encodes binary data as text."
        ));
        assert!(!contains_words("  ", "anything"));
    }
}
