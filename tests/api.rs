//! Tests of the public API, from outside the crate.

use std::collections::HashMap;

use log_sampler::{
    Deduplicator, Emission, Format, Level, PerKeySampler, RateSampler, Record, Reservoir,
    SamplerError, Template, parse_timestamp_ms,
};
use proptest::prelude::*;

fn info(message: &str) -> Record {
    Record::new(message, Level::Info)
}

fn per_key(first: u64, then_every: u64) -> PerKeySampler {
    PerKeySampler::new(first, then_every).unwrap()
}

fn near(left: f64, right: f64) -> bool {
    (left - right).abs() < 1e-9
}

#[test]
fn reservoir_keeps_exactly_the_capacity_and_is_deterministic() {
    let sample = |seed: u64| {
        let mut reservoir = Reservoir::new(100, seed).unwrap();
        for i in 0..5_000_u32 {
            reservoir.offer(i);
        }
        reservoir
    };
    let first = sample(7);
    assert_eq!(first.items().len(), 100);
    assert_eq!(first.len(), 100);
    assert_eq!(first.capacity(), 100);
    assert_eq!(first.seen(), 5_000);
    assert_eq!(first.items(), sample(7).items());
    assert_ne!(first.items(), sample(8).items());
    assert!(near(first.weight(), 50.0));
    let stats = first.stats();
    assert_eq!(
        (stats.kept, stats.dropped, stats.tracked),
        (100, 4_900, 100)
    );
    assert!(near(stats.weight_sum, 5_000.0));
    assert_eq!(first.into_items().len(), 100);
}

#[test]
fn reservoir_with_a_short_stream_keeps_everything() {
    let mut reservoir = Reservoir::new(10, 1).unwrap();
    assert!(reservoir.is_empty());
    assert!(near(reservoir.weight(), 0.0));
    assert!(near(reservoir.stats().weight_sum, 0.0));
    for i in 0..4 {
        reservoir.offer(i);
    }
    assert_eq!(reservoir.items(), &[0, 1, 2, 3]);
    assert!(near(reservoir.weight(), 1.0));
}

#[test]
fn reservoir_rejects_bad_capacity() {
    for capacity in [0, 1_000_001] {
        let error = Reservoir::<u8>::new(capacity, 1).unwrap_err();
        assert_eq!(error.code(), "invalid_config");
    }
}

#[test]
fn reservoir_is_roughly_uniform() {
    let mut counts = [0_u32; 10];
    for seed in 0..2_000_u64 {
        let mut reservoir = Reservoir::new(1, seed).unwrap();
        for i in 0..10_usize {
            reservoir.offer(i);
        }
        counts[reservoir.items()[0]] += 1;
    }
    for count in counts {
        assert!((120..=280).contains(&count), "count {count}");
    }
}

#[test]
fn merged_reservoirs_keep_the_weights() {
    // 20000 seeded runs, tolerance of 2 %.
    let mut from_a = 0_u32;
    let mut total = 0_u32;
    for run in 0..20_000_u64 {
        let mut a = Reservoir::new(10, run).unwrap();
        let mut b = Reservoir::new(10, run + 1_000_000).unwrap();
        for i in 0..300_u32 {
            a.offer((0_u8, i));
        }
        for i in 0..100_u32 {
            b.offer((1_u8, i));
        }
        let merged = Reservoir::merge(a, b).unwrap();
        assert_eq!(merged.seen(), 400);
        assert_eq!(merged.items().len(), 10);
        for (side, _) in merged.items() {
            total += 1;
            if *side == 0 {
                from_a += 1;
            }
        }
    }
    let share = f64::from(from_a) / f64::from(total);
    assert!((share - 0.75).abs() < 0.02, "share {share}");
}

#[test]
fn merge_handles_short_and_mismatched_reservoirs() {
    let mut a = Reservoir::new(5, 1).unwrap();
    let mut b = Reservoir::new(5, 2).unwrap();
    a.offer(1);
    b.offer(2);
    b.offer(3);
    let merged = Reservoir::merge(a, b).unwrap();
    let mut items = merged.items().to_vec();
    items.sort_unstable();
    assert_eq!(items, vec![1, 2, 3]);
    assert_eq!(merged.seen(), 3);
    let small = Reservoir::<u8>::new(3, 1).unwrap();
    let large = Reservoir::<u8>::new(4, 1).unwrap();
    assert!(Reservoir::merge(small, large).is_err());
}

#[test]
fn rate_sampler_decides_by_key() {
    let seed = 5;
    let sampler = RateSampler::new(0.01, seed).unwrap();
    assert!(near(sampler.rate(), 0.01));
    let mut kept = 0;
    for i in 0..100_000 {
        let id = format!("trace-{i}");
        let first = sampler.keeps(&id);
        for _ in 0..3 {
            assert_eq!(sampler.keeps(&id), first);
        }
        if first {
            kept += 1;
        }
    }
    assert!((700..=1_300).contains(&kept), "kept {kept}");
}

#[test]
fn rate_sampler_keeps_all_lines_of_a_trace_together() {
    let mut sampler = RateSampler::new(0.01, 9).unwrap();
    let mut seen_kept = 0;
    for i in 0..2_000 {
        let id = format!("trace_id-{i}");
        let results: Vec<bool> = (0..4)
            .map(|n| {
                sampler
                    .offer(&info(&format!("line {n}")).with_key(&id))
                    .is_some()
            })
            .collect();
        assert!(results.iter().all(|r| *r == results[0]), "trace {id}");
        if results[0] {
            seen_kept += 1;
        }
    }
    assert!(seen_kept > 0);
    let stats = sampler.stats();
    assert_eq!(stats.seen, 8_000);
    assert_eq!(stats.kept + stats.dropped, 8_000);
}

#[test]
fn rate_sampler_weights_errors_and_keyless_lines() {
    let mut sampler = RateSampler::new(0.0, 1).unwrap();
    assert_eq!(sampler.offer(&info("quiet")), None);
    let error = Record::new("boom", Level::Error);
    let fatal = Record::new("dead", Level::Fatal);
    assert_eq!(sampler.offer(&error), Some(1.0));
    assert_eq!(sampler.offer(&fatal), Some(1.0));
    let mut strict = RateSampler::new(0.0, 1).unwrap().keep_errors(false);
    assert_eq!(strict.offer(&error), None);
    let mut all = RateSampler::new(1.0, 1).unwrap();
    assert_eq!(all.offer(&info("keyless")), Some(1.0));
    let mut half = RateSampler::new(0.5, 3).unwrap();
    let kept = (0..2_000)
        .filter(|_| half.offer(&info("x")).is_some())
        .count();
    assert!((800..=1_200).contains(&kept), "kept {kept}");
    assert!(near(
        half.stats().weight_sum,
        2.0 * f64::from(u32::try_from(kept).unwrap())
    ));
}

#[test]
fn rate_sampler_rejects_bad_rates() {
    for rate in [-0.1, 1.1, f64::NAN] {
        assert!(RateSampler::new(rate, 1).is_err());
    }
}

#[test]
fn per_key_keeps_the_first_lines_then_one_in_n() {
    let mut sampler = per_key(2, 3);
    let kept: Vec<usize> = (0..12)
        .filter(|_| true)
        .enumerate()
        .filter(|(_, _)| true)
        .map(|(i, _)| i)
        .filter(|_| sampler.offer_key("a").unwrap().is_some())
        .collect();
    assert_eq!(kept, vec![0, 1, 4, 7, 10]);
    assert_eq!(sampler.offer_key("b").unwrap(), Some(1.0));
    let mut weights = per_key(1, 4);
    assert_eq!(weights.offer_key("k").unwrap(), Some(1.0));
    for _ in 0..3 {
        assert_eq!(weights.offer_key("k").unwrap(), None);
    }
    assert_eq!(weights.offer_key("k").unwrap(), Some(4.0));
}

#[test]
fn per_key_weights_add_up_for_complete_windows() {
    let mut sampler = per_key(3, 5);
    let mut sum = 0.0;
    for _ in 0..13 {
        sum += sampler.offer_key("k").unwrap().unwrap_or(0.0);
    }
    assert!(near(sum, 13.0));
}

#[test]
fn per_key_passes_errors_and_validates_config() {
    let mut sampler = per_key(0, 1000);
    let error = Record::new("boom", Level::Error);
    assert_eq!(sampler.offer(&error).unwrap(), Some(1.0));
    assert_eq!(sampler.offer(&info("x")).unwrap(), None);
    let mut strict = per_key(0, 1000).keep_errors(false);
    assert_eq!(strict.offer(&error).unwrap(), None);
    assert!(PerKeySampler::new(1, 0).is_err());
    assert!(per_key(1, 1).max_keys(1).is_err());
    assert!(per_key(1, 1).max_keys(10_000_001).is_err());
    let long = "k".repeat(1_025);
    let failure = per_key(1, 1).offer_key(&long).unwrap_err();
    assert_eq!(failure.code(), "input_too_large");
}

#[test]
fn per_key_table_is_bounded() {
    let mut sampler = per_key(1, 10).max_keys(4).unwrap();
    for i in 0..100 {
        sampler.offer_key(&format!("key-{i}")).unwrap();
        assert!(sampler.stats().tracked <= 4);
    }
    for i in 0..10 {
        sampler.offer_key(&format!("key-{}", 90 + i % 3)).unwrap();
    }
    assert!(sampler.stats().tracked <= 4);
}

#[test]
fn memory_is_bounded_by_the_configuration_not_by_the_input() {
    // The stream below holds 2000000 lines, every one with a new key.
    let mut sampler = per_key(1, 10).max_keys(1_000).unwrap();
    for i in 0..2_000_000_u32 {
        sampler.offer_key(&format!("k{i}")).unwrap();
        if i % 100_000 == 0 {
            assert!(sampler.stats().tracked <= 1_000);
        }
    }
    let stats = sampler.stats();
    assert!(stats.tracked <= 1_000, "tracked {}", stats.tracked);
    assert_eq!(stats.seen, 2_000_000);
}

#[test]
fn deduplicator_memory_is_bounded() {
    let mut dedup = Deduplicator::new(1_000_000, 1_000).unwrap();
    for i in 0..200_000_u64 {
        dedup.offer(i, &info(&format!("e{i}"))).unwrap();
        if i % 20_000 == 0 {
            assert!(dedup.stats().tracked <= 1_000);
        }
    }
    assert!(dedup.stats().tracked <= 1_000);
}

#[test]
fn template_replaces_variable_parts() {
    let cases = [
        ("user 42 took 13ms", "user <num> took <num>ms"),
        ("id 123e4567-e89b-12d3-a456-426614174000 ok", "id <uuid> ok"),
        ("ID=123E4567-E89B-12D3-A456-426614174000;", "ID=<uuid>;"),
        ("from 192.168.0.1 port 8080", "from <ip> port <num>"),
        (
            "addr 0xdeadbeef and 9f86d081884c7d65",
            "addr <hex> and <hex>",
        ),
        ("said \"hello 42\" and 'x y'", "said <str> and <str>"),
        ("don't 5", "don't <num>"),
        ("x=42,y=7", "x=<num>,y=<num>"),
        ("took 1.5s", "took <num>s"),
        ("user42 abc123", "user42 abc123"),
        ("say \"oops 5", "say \"oops <num>"),
        ("plain words", "plain words"),
        ("", ""),
        ("escaped \"a\\\"b\" 1", "escaped <str> <num>"),
    ];
    for (input, want) in cases {
        let template = Template::of(input).unwrap();
        assert_eq!(template.as_str(), want, "input {input:?}");
        assert_eq!(template.to_string(), want);
    }
    assert_eq!(
        Template::of("user 42 took 13ms").unwrap().as_str(),
        "user <num> took <num>ms"
    );
}

#[test]
fn template_rejects_huge_input() {
    let huge = "a".repeat(65_537);
    let error = Template::of(&huge).unwrap_err();
    assert_eq!(error.code(), "input_too_large");
    assert!(error.to_string().len() < 200);
}

fn drain(dedup: &mut Deduplicator, time: u64, text: &str) -> Vec<Emission> {
    dedup.offer(time, &info(text)).unwrap()
}

#[test]
fn deduplicator_collapses_repeats_into_one_summary() {
    let mut dedup = Deduplicator::new(10_000, 100).unwrap();
    let mut lines = 0;
    let mut summaries = Vec::new();
    for i in 0..38_u64 {
        for emission in drain(&mut dedup, i * 10, &format!("disk {i} full")) {
            match emission {
                Emission::Line(_) => lines += 1,
                Emission::Summary(summary) => summaries.push(summary),
            }
        }
    }
    for emission in dedup.flush() {
        if let Emission::Summary(summary) = emission {
            summaries.push(summary);
        }
    }
    assert_eq!(lines, 1);
    assert_eq!(summaries.len(), 1);
    let summary = &summaries[0];
    assert_eq!(
        (summary.repeated, summary.first_ms, summary.last_ms),
        (37, 0, 370)
    );
    assert_eq!(
        summary.to_string(),
        "disk 0 full repeated=37 first=0 last=370"
    );
    let stats = dedup.stats();
    assert_eq!((stats.seen, stats.kept, stats.dropped), (38, 1, 37));
    assert_eq!(stats.tracked, 0);
}

#[test]
fn deduplicator_closes_the_window() {
    let mut dedup = Deduplicator::new(100, 10).unwrap();
    assert_eq!(drain(&mut dedup, 0, "job 1 done").len(), 1);
    assert_eq!(drain(&mut dedup, 10, "job 2 done").len(), 0);
    let third = drain(&mut dedup, 200, "job 3 done");
    assert_eq!(third.len(), 2);
    assert!(matches!(&third[0], Emission::Summary(s) if s.repeated == 1));
    assert!(matches!(&third[1], Emission::Line(l) if l.message == "job 3 done"));
    assert_eq!(dedup.flush().len(), 0);
}

#[test]
fn deduplicator_passes_errors() {
    let error = Record::new("boom", Level::Error);
    let mut dedup = Deduplicator::new(100, 10).unwrap();
    for _ in 0..3 {
        let out = dedup.offer(1, &error).unwrap();
        assert!(matches!(out.as_slice(), [Emission::Line(_)]));
    }
    let mut strict = Deduplicator::new(100, 10).unwrap().keep_errors(false);
    assert_eq!(strict.offer(1, &error).unwrap().len(), 1);
    assert_eq!(strict.offer(2, &error).unwrap().len(), 0);
}

#[test]
fn deduplicator_emits_pending_summaries_when_full() {
    let mut dedup = Deduplicator::new(1_000, 2).unwrap();
    drain(&mut dedup, 0, "xa");
    drain(&mut dedup, 1, "xa");
    drain(&mut dedup, 2, "xb");
    let out = drain(&mut dedup, 3, "xc");
    assert!(
        out.iter()
            .any(|e| matches!(e, Emission::Summary(s) if s.repeated == 1))
    );
}

#[test]
fn deduplicator_validates_config_and_input() {
    assert!(Deduplicator::new(0, 10).is_err());
    assert!(Deduplicator::new(10, 1).is_err());
    assert!(Deduplicator::new(10, 1_000_001).is_err());
    let mut dedup = Deduplicator::new(10, 10).unwrap();
    let huge = info(&"a".repeat(65_537));
    assert_eq!(dedup.offer(0, &huge).unwrap_err().code(), "input_too_large");
}

#[test]
fn deduplicator_weights_add_up_to_the_input() {
    let mut dedup = Deduplicator::new(500, 50).unwrap();
    let mut total = 0_u64;
    let mut handle = |emissions: Vec<Emission>| {
        for emission in emissions {
            total += match emission {
                Emission::Line(line) => {
                    assert!(near(line.sample_weight, 1.0));
                    1
                }
                Emission::Summary(summary) => summary.repeated,
            };
        }
    };
    for i in 0..300_u64 {
        let text = format!("worker {} said hi", i % 7);
        handle(dedup.offer(i * 3, &info(&text)).unwrap());
    }
    handle(dedup.flush());
    assert_eq!(total, 300);
}

fn message(kind: usize, n: u32) -> String {
    match kind {
        0 => format!("user {n} logged in"),
        1 => format!("disk {n} full"),
        2 => format!("job {n} done"),
        _ => "timeout".to_owned(),
    }
}

fn render(emissions: &[Emission]) -> Vec<String> {
    emissions
        .iter()
        .map(|emission| match emission {
            Emission::Line(line) => format!("L:{}", line.message),
            Emission::Summary(s) => {
                format!(
                    "S:{}|{}|{}|{}",
                    s.message, s.repeated, s.first_ms, s.last_ms
                )
            }
        })
        .collect()
}

type Pending = (u64, u64, u64, String);

fn summary_line(group: &Pending) -> Option<String> {
    (group.2 > 0).then(|| format!("S:{}|{}|{}|{}", group.3, group.2, group.0, group.1))
}

/// The obviously correct version: it keeps the whole input and groups it by template.
fn simple(lines: &[(u64, String)], window: u64) -> Vec<String> {
    let mut groups: HashMap<String, Pending> = HashMap::new();
    let mut out = Vec::new();
    for (time, text) in lines {
        let template = Template::of(text).unwrap().to_string();
        let merged = match groups.get_mut(&template) {
            Some(group) if time.saturating_sub(group.0) < window => {
                group.1 = group.1.max(*time);
                group.2 += 1;
                true
            }
            _ => false,
        };
        if merged {
            continue;
        }
        if let Some(old) = groups.remove(&template) {
            out.extend(summary_line(&old));
        }
        out.push(format!("L:{text}"));
        groups.insert(template, (*time, *time, 0, text.clone()));
    }
    for group in groups.values() {
        out.extend(summary_line(group));
    }
    out
}

proptest! {
    #[test]
    fn deduplicator_matches_the_simple_version(
        steps in prop::collection::vec((0_u64..40, 0_usize..4, 0_u32..100), 0..60),
        window in 1_u64..200,
    ) {
        let mut now = 0;
        let mut lines = Vec::new();
        for (delta, kind, n) in steps {
            now += delta;
            lines.push((now, message(kind, n)));
        }
        let mut dedup = Deduplicator::new(window, 100).unwrap();
        let mut got = Vec::new();
        for (time, text) in &lines {
            got.extend(render(&dedup.offer(*time, &info(text)).unwrap()));
        }
        got.extend(render(&dedup.flush()));
        got.sort();
        let mut want = simple(&lines, window);
        want.sort();
        prop_assert_eq!(got, want);
    }

    #[test]
    fn reservoir_weights_sum_to_the_input(count in 0_u32..500, capacity in 1_usize..50) {
        let mut reservoir = Reservoir::new(capacity, 3).unwrap();
        for i in 0..count {
            reservoir.offer(i);
        }
        let len = u32::try_from(reservoir.len()).unwrap();
        let sum = reservoir.weight() * f64::from(len);
        prop_assert!((sum - f64::from(count)).abs() < 1e-6);
        prop_assert!(reservoir.len() <= capacity);
    }

    #[test]
    fn templates_accept_any_text(text in "\\PC{0,80}") {
        let template = Template::of(&text).unwrap();
        prop_assert_eq!(Template::of(&text).unwrap(), template);
    }

    // Without quotes: a placeholder next to a quote can turn plain text into a quoted string, as in `''0`.
    #[test]
    fn templates_of_unquoted_text_do_not_grow_again(text in "[\\PC&&[^'\"]]{0,80}") {
        let template = Template::of(&text).unwrap();
        let again = Template::of(template.as_str()).unwrap();
        prop_assert!(again.as_str().chars().count() <= template.as_str().chars().count());
    }
}

#[test]
fn parses_text_records() {
    let format = Format::default();
    let line = "2024-01-01T00:00:00Z ERROR payment failed trace_id=abc123";
    let record = Record::parse(line, &format).unwrap();
    assert_eq!(record.level, Level::Error);
    assert!(record.level.is_error());
    assert_eq!(record.key.as_deref(), Some("abc123"));
    assert_eq!(record.timestamp_ms(), Some(1_704_067_200_000));
    assert_eq!(record.message, "ERROR payment failed trace_id=abc123");
    assert_eq!(record.to_line(false), line);
    assert_eq!(record.to_line(true), format!("{line} sample_weight=1"));
    let plain = Record::parse("just words", &format).unwrap();
    assert_eq!(plain.level, Level::Info);
    assert_eq!(plain.key, None);
    assert_eq!(plain.timestamp, None);
    let stamped = Record::parse("x timestamp=1700000000 trace_id=\"q\"", &format).unwrap();
    assert_eq!(stamped.timestamp_ms(), Some(1_700_000_000_000));
    assert_eq!(stamped.key.as_deref(), Some("q"));
}

#[test]
fn parses_json_records_with_custom_fields() {
    let format = Format {
        json: true,
        message_field: "msg".to_owned(),
        level_field: "lvl".to_owned(),
        timestamp_field: "ts".to_owned(),
        ..Format::default()
    };
    let line =
        "{\"msg\":\"hello\",\"lvl\":\"ERROR\",\"ts\":\"2024-01-01T00:00:00Z\",\"trace_id\":7}";
    let mut record = Record::parse(line, &format).unwrap();
    assert_eq!(record.message, "hello");
    assert_eq!(record.level, Level::Error);
    assert_eq!(record.key.as_deref(), Some("7"));
    assert_eq!(record.timestamp_ms(), Some(1_704_067_200_000));
    record.sample_weight = 2.5;
    assert!(record.to_line(true).contains("\"sample_weight\":2.5"));
    let bare = Record::parse("{\"other\":null}", &format).unwrap();
    assert_eq!(bare.message, "{\"other\":null}");
    assert_eq!(bare.level, Level::Info);
    assert_eq!(bare.key, None);
}

#[test]
fn rejects_bad_records() {
    let json = Format {
        json: true,
        ..Format::default()
    };
    for line in ["not json", "[1,2]", "{\"a\":"] {
        let error = Record::parse(line, &json).unwrap_err();
        assert_eq!(error.code(), "invalid_input", "line {line:?}");
    }
    let huge = "a".repeat(65_537);
    let text = Format::default();
    assert_eq!(
        Record::parse(&huge, &text).unwrap_err().code(),
        "input_too_large"
    );
    let long_key = format!("x trace_id={}", "k".repeat(1_025));
    assert_eq!(
        Record::parse(&long_key, &text).unwrap_err().code(),
        "input_too_large"
    );
    let deep = format!("{}1{}", "[".repeat(500), "]".repeat(500));
    assert!(Record::parse(&deep, &json).is_err());
}

#[test]
fn builds_records_in_memory() {
    let record = Record::new("hi", Level::Warn)
        .with_key("k")
        .with_timestamp("1700000000");
    assert_eq!(record.key.as_deref(), Some("k"));
    assert_eq!(record.timestamp_ms(), Some(1_700_000_000_000));
    assert!(Level::Fatal.is_error());
    assert!(!Level::Warn.is_error());
    assert_eq!(Level::parse("CRITICAL"), Some(Level::Fatal));
    assert_eq!(Level::parse("nope"), None);
    assert_eq!(Level::parse("warning"), Some(Level::Warn));
    assert_eq!(Level::parse("dbg"), Some(Level::Debug));
    assert_eq!(Level::parse("trace"), Some(Level::Trace));
}

#[test]
fn parses_timestamps() {
    assert_eq!(parse_timestamp_ms("1970-01-01T00:00:01Z"), Some(1_000));
    assert_eq!(
        parse_timestamp_ms("2024-01-01T00:00:00Z"),
        Some(1_704_067_200_000)
    );
    assert_eq!(
        parse_timestamp_ms("2024-01-01T01:00:00+01:00"),
        Some(1_704_067_200_000)
    );
    assert_eq!(
        parse_timestamp_ms("2023-12-31T23:00:00-01:00"),
        Some(1_704_067_200_000)
    );
    assert_eq!(
        parse_timestamp_ms("2024-01-01T00:00:00.5Z"),
        Some(1_704_067_200_500)
    );
    assert_eq!(
        parse_timestamp_ms("2024-01-01 00:00:00"),
        Some(1_704_067_200_000)
    );
    assert_eq!(parse_timestamp_ms("1700000000"), Some(1_700_000_000_000));
    assert_eq!(parse_timestamp_ms("1700000000123"), Some(1_700_000_000_123));
    let bad = [
        "",
        "garbage",
        "2024-13-01T00:00:00Z",
        "2024-01-01T25:00:00Z",
        "2024-01-01T00:00:00.Z",
        "2024-01-01T00:00:00+0100",
        "2024-01-01T00:00:00++1:00",
        "2024-01-01T00:00:00Zjunk",
        "1969-12-31T00:00:00Z",
        "2024/01/01T00:00:00Z",
        "99999999999999999999999",
        "2024-01-01T00:00:0\u{e9}Z",
    ];
    for text in bad {
        assert_eq!(parse_timestamp_ms(text), None, "text {text:?}");
    }
}

#[test]
fn errors_have_stable_codes_and_short_messages() {
    let config = SamplerError::InvalidConfig("x".to_owned());
    let io = SamplerError::from(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
    assert_eq!(config.code(), "invalid_config");
    assert_eq!(io.code(), "io");
    assert!(io.to_string().starts_with("[io]"));
    assert_eq!(
        SamplerError::InputTooLarge { limit: 5 }.code(),
        "input_too_large"
    );
    assert_eq!(
        SamplerError::InputTooLarge { limit: 5 }.to_string(),
        "[input_too_large] input exceeds 5 bytes"
    );
    let error = Reservoir::<u8>::new(0, 1).unwrap_err();
    assert!(error.to_string().len() < 200);
    let stats = Reservoir::<u8>::new(1, 1).unwrap().stats();
    assert!(stats.to_string().starts_with("seen=0 kept=0"));
}
