//! Detects translations that slid off their cues.
//!
//! The model gets `[[ID]] text` pairs and only has to echo the IDs back. A
//! response can contain every ID and still be wrong: if the model splits one
//! subtitle into two IDs (typically a two-line cue), every following
//! translation lands one ID later, and the text that no longer fits before the
//! batch's last ID is silently dropped. Checking only "are all IDs present"
//! cannot see that.
//!
//! Subtitle lengths are a strong fingerprint: a translation's length tracks
//! its source's length cue by cue (r ≈ 0.85–0.95 on real films). When the text
//! is shifted, the lengths stop matching at shift 0 but match again at shift
//! ±1 or ±2. We scan short windows and flag the ones where that happens.

/// Cues per window. Short enough to localise a shift, long enough for a
/// stable correlation.
const WINDOW: usize = 12;
/// Largest cue shift we look for, in either direction.
const MAX_SHIFT: isize = 2;
/// A window is suspicious only if its unshifted correlation is below this...
const LOW_R: f64 = 0.3;
/// ...and some shifted correlation beats it by at least this much.
const SHIFT_GAIN: f64 = 0.3;

/// Where a batch looked shifted, as indices into the slices that were checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Misalignment {
    /// First cue index of the first flagged window.
    pub start: usize,
    /// One past the last cue index of the last flagged window.
    pub end: usize,
    /// Number of flagged windows (lower is better when comparing attempts).
    pub bad_windows: usize,
}

/// Visible length of a cue: markup tags and the `<br>` line marker removed,
/// whitespace runs counted once.
fn visible_len(text: &str) -> f64 {
    let mut n = 0usize;
    let mut in_tag = false;
    let mut prev_space = true;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if in_tag => {}
            c if c.is_whitespace() => {
                if !prev_space {
                    n += 1;
                }
                prev_space = true;
            }
            _ => {
                n += 1;
                prev_space = false;
            }
        }
    }
    n as f64
}

/// Pearson correlation; 0 when either side has no variance.
fn corr(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len().min(y.len());
    if n < 2 {
        return 0.0;
    }
    let (x, y) = (&x[..n], &y[..n]);
    let mx = x.iter().sum::<f64>() / n as f64;
    let my = y.iter().sum::<f64>() / n as f64;
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (a, b) in x.iter().zip(y) {
        sxy += (a - mx) * (b - my);
        sxx += (a - mx) * (a - mx);
        syy += (b - my) * (b - my);
    }
    if sxx == 0.0 || syy == 0.0 {
        0.0
    } else {
        sxy / (sxx.sqrt() * syy.sqrt())
    }
}

/// Look for a cue shift between `source` and `translated` (same length, same
/// order). Only windows that reach index `check_from` or later are reported,
/// so already-accepted context cues can be included for coverage without
/// being re-judged on their own.
pub fn find_misalignment<S: AsRef<str>, T: AsRef<str>>(
    source: &[S],
    translated: &[T],
    check_from: usize,
) -> Option<Misalignment> {
    let n = source.len().min(translated.len());
    if n < WINDOW {
        return None;
    }
    let ls: Vec<f64> = source[..n].iter().map(|s| visible_len(s.as_ref())).collect();
    let lt: Vec<f64> = translated[..n].iter().map(|s| visible_len(s.as_ref())).collect();

    let mut flagged: Vec<usize> = Vec::new();
    for st in 0..=(n - WINDOW) {
        if st + WINDOW <= check_from {
            continue;
        }
        let src = &ls[st..st + WINDOW];
        let r0 = corr(src, &lt[st..st + WINDOW]);
        if r0 >= LOW_R {
            continue;
        }
        let best_shifted = (-MAX_SHIFT..=MAX_SHIFT)
            .filter(|k| *k != 0)
            .filter_map(|k| {
                let a = st as isize + k;
                if a < 0 || a as usize + WINDOW > n {
                    None
                } else {
                    Some(corr(src, &lt[a as usize..a as usize + WINDOW]))
                }
            })
            .fold(f64::NEG_INFINITY, f64::max);
        if best_shifted > r0 + SHIFT_GAIN {
            flagged.push(st);
        }
    }

    match (flagged.first(), flagged.last()) {
        (Some(&first), Some(&last)) => Some(Misalignment {
            start: first,
            end: last + WINDOW,
            bad_windows: flagged.len(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic cue texts of varied length (a, aa, aaaa, ...).
    fn cues(n: usize) -> Vec<String> {
        (0..n).map(|i| "x".repeat(4 + (i * 37 % 41))).collect()
    }

    /// A "translation": ~1.2x longer with a little jitter.
    fn translate(src: &[String]) -> Vec<String> {
        src.iter()
            .enumerate()
            .map(|(i, s)| "y".repeat(s.len() * 6 / 5 + i % 3))
            .collect()
    }

    #[test]
    fn aligned_batch_passes() {
        let src = cues(200);
        let trn = translate(&src);
        assert_eq!(find_misalignment(&src, &trn, 0), None);
    }

    #[test]
    fn split_cue_shift_is_flagged() {
        // Cue 50 is split into two IDs: everything after it lands one ID late,
        // and the batch's last translation falls off the end.
        let src = cues(200);
        let good = translate(&src);
        let mut trn = good[..50].to_vec();
        trn.push("y".repeat(10)); // first half of cue 50
        trn.extend_from_slice(&good[50..199]);
        let m = find_misalignment(&src, &trn, 0).expect("shift should be detected");
        assert!(m.start <= 55 && m.end >= 60, "{:?}", m);
    }

    #[test]
    fn shift_only_in_context_is_ignored() {
        let src = cues(40);
        let good = translate(&src);
        let mut trn = vec!["y".repeat(9)];
        trn.extend_from_slice(&good[..39]);
        // Everything is shifted, but we only ask about cues from 40 on.
        assert_eq!(find_misalignment(&src, &trn, 40), None);
    }

    #[test]
    fn tags_and_breaks_do_not_count() {
        assert_eq!(visible_len("<i>Hello</i><br>world"), 10.0);
        assert_eq!(visible_len("a  b"), 3.0);
    }

    #[test]
    fn identical_short_cues_are_not_flagged() {
        // "Pull!" x 30: no length variance, nothing to judge.
        let src: Vec<String> = vec!["Pull!".into(); 30];
        let trn: Vec<String> = vec!["Húzd!".into(); 30];
        assert_eq!(find_misalignment(&src, &trn, 0), None);
    }

    /// Replays a real source/translation pair through the check batch by batch.
    /// Run with: UAIST_ALIGN_SRC=a.srt UAIST_ALIGN_TRN=b.srt cargo test replay -- --ignored --nocapture
    #[test]
    #[ignore]
    fn replay_real_files() {
        let (Ok(src), Ok(trn)) = (std::env::var("UAIST_ALIGN_SRC"), std::env::var("UAIST_ALIGN_TRN")) else {
            return;
        };
        let batch: usize = std::env::var("UAIST_ALIGN_BATCH").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        let s = crate::srt::SrtFile::parse(std::path::Path::new(&src)).unwrap();
        let t = crate::srt::SrtFile::parse(std::path::Path::new(&trn)).unwrap();
        let st: Vec<&str> = s.blocks.iter().map(|b| b.text.as_str()).collect();
        let tt: Vec<&str> = t.blocks.iter().map(|b| b.text.as_str()).collect();
        let mut i = 0;
        while i < st.len() {
            let end = (i + batch).min(st.len());
            let ctx = i.saturating_sub(10);
            let r = find_misalignment(&st[ctx..end], &tt[ctx..end], i - ctx);
            println!(
                "batch {:>4}-{:>4}: {}",
                s.blocks[i].id,
                s.blocks[end - 1].id,
                match r {
                    Some(m) => format!(
                        "SHIFTED around #{}-#{} ({} windows)",
                        s.blocks[ctx + m.start].id,
                        s.blocks[ctx + m.end - 1].id,
                        m.bad_windows
                    ),
                    None => "ok".into(),
                }
            );
            i = end;
        }
    }
}
