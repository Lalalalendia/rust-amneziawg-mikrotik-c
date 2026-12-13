use awg_proxy_rust::config::error::ErrorKind;
use awg_proxy_rust::config::fallback::{FallbackChain, FallbackProfile};
use awg_proxy_rust::config::number::NumberRange;
use awg_proxy_rust::config::profile::ProfileNumbers;
use awg_proxy_rust::config::templates::TemplateInputs;
use awg_proxy_rust::config::validation::{JunkBudget, validate_profiles};

const BUDGET: JunkBudget = JunkBudget {
    max_packets: 1024,
    max_datagram_bytes: 65_507,
    max_total_bytes: 8 * 1024 * 1024,
};

const HEADERS: [NumberRange; 4] = [
    NumberRange { low: 1, high: 1 },
    NumberRange { low: 2, high: 2 },
    NumberRange { low: 3, high: 3 },
    NumberRange { low: 4, high: 4 },
];

fn primary() -> ProfileNumbers {
    ProfileNumbers {
        junk_count: 3,
        junk_min: 30,
        junk_max: 500,
        padding: [12; 4],
        headers: HEADERS,
        random_trailers: false,
        disable_cookies: false,
    }
}

fn stage(s4: i32, hp: bool) -> FallbackProfile<'static> {
    FallbackProfile {
        padding: [12, 12, 12, s4],
        headers: HEADERS,
        header_protection_requested: hp,
        random_trailers: false,
        templates: TemplateInputs { values: [None; 5] },
    }
}

fn empty_chain() -> FallbackChain<'static> {
    FallbackChain {
        stages: [None, None, None],
    }
}

#[test]
fn shared_reference_cases() {
    let fixture = include_str!("fixtures/profile_validation.tsv");
    let mut count = 0;
    for line in fixture.lines().skip(1) {
        let columns: [&str; 19] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let signed = |index: usize| columns[index].parse::<i32>().unwrap();
        let unsigned = |index: usize| columns[index].parse::<u32>().unwrap();
        let profile = ProfileNumbers {
            junk_count: signed(1),
            junk_min: signed(2),
            junk_max: signed(3),
            padding: [signed(4), signed(5), signed(6), signed(7)],
            headers: std::array::from_fn(|index| NumberRange {
                low: unsigned(8 + index * 2),
                high: unsigned(9 + index * 2),
            }),
            random_trailers: false,
            disable_cookies: false,
        };
        let actual = validate_profiles(&profile, &empty_chain(), signed(16) == 1, BUDGET);
        assert_eq!(actual.is_ok(), columns[18] == "1", "{}", columns[0]);
        count += 1;
    }
    assert_eq!(count, 33);
}

#[test]
fn maximum_headroom_covers_all_profiles() {
    let chain = FallbackChain {
        stages: [
            Some(stage(64, false)),
            Some(stage(256, false)),
            Some(stage(32, true)),
        ],
    };
    let summary = validate_profiles(&primary(), &chain, true, BUDGET).unwrap();
    assert_eq!(summary.profile_count, 4);
    assert_eq!(summary.maximum_s4, 256);
    assert_eq!(summary.junk.payload_bytes, 1500);
    assert_eq!(summary.junk.length_table_bytes, 12);
}

#[test]
fn fallback_protection_requires_key() {
    let chain = FallbackChain {
        stages: [Some(stage(12, true)), None, None],
    };
    let error = validate_profiles(&primary(), &chain, false, BUDGET).unwrap_err();
    assert_eq!(error.field, "AWG_FB_HP");
    assert_eq!(error.kind, ErrorKind::Missing);
}

#[test]
fn fallback_padding_uses_its_own_protection_flag() {
    let chain = FallbackChain {
        stages: [Some(stage(0, false)), Some(stage(11, true)), None],
    };
    let error = validate_profiles(&primary(), &chain, true, BUDGET).unwrap_err();
    assert_eq!(error.field, "AWG_FB2_S4");
    assert_eq!(error.kind, ErrorKind::OutOfRange);
}

#[test]
fn fallback_range_overlap_is_rejected_with_stage_field() {
    let mut profile = stage(12, false);
    profile.headers[3] = profile.headers[0];
    let chain = FallbackChain {
        stages: [Some(stage(12, false)), Some(profile), None],
    };
    let error = validate_profiles(&primary(), &chain, false, BUDGET).unwrap_err();
    assert_eq!(error.field, "AWG_FB2_H4");
}

#[test]
fn manually_constructed_chain_cannot_skip_stage() {
    let chain = FallbackChain {
        stages: [None, Some(stage(12, false)), None],
    };
    let error = validate_profiles(&primary(), &chain, false, BUDGET).unwrap_err();
    assert_eq!(error.field, "AWG_FB_H1");
    assert_eq!(error.kind, ErrorKind::Missing);
}

#[test]
fn budget_is_explicit_and_includes_length_table() {
    let mut budget = BUDGET;
    budget.max_total_bytes = 1511;
    assert!(validate_profiles(&primary(), &empty_chain(), false, budget).is_err());
    budget.max_total_bytes = 1512;
    assert!(validate_profiles(&primary(), &empty_chain(), false, budget).is_ok());
}

#[test]
fn inactive_junk_needs_no_allocation() {
    let mut profile = primary();
    profile.junk_count = 0;
    let budget = JunkBudget {
        max_packets: 0,
        max_datagram_bytes: 0,
        max_total_bytes: 0,
    };
    let summary = validate_profiles(&profile, &empty_chain(), false, budget).unwrap();
    assert_eq!(summary.junk.payload_bytes, 0);
    assert_eq!(summary.junk.length_table_bytes, 0);
}
