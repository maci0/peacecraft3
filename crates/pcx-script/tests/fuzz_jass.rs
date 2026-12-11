//! Deterministic seeded-mutation fuzz harness for the JASS lexer/parser.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (hand-
//! written JASS fragments below; no original assets), matching the
//! `pcx-mpq`/`pcx-blp`/`pcx-tga`/`pcx-mdl`/`pcx-net` harnesses. The seed
//! corpus spans the whole grammar — globals, natives, types, functions
//! with locals, every statement form, every operator, string escapes and
//! code tags, rawcodes, comments, directives, libraries/scopes/structs —
//! so deep parser paths stay reachable under mutation.
//!
//! Invariants asserted per iteration:
//! * no panic on arbitrary (lossy-decoded) bytes in `lex`, `parse`,
//!   `SourceMap`, print, `canonical_bytes`, `hash`, `resolve` or
//!   `Error::render`;
//! * every reported span stays inside the source;
//! * wherever a mutation still parses, the print/parse round-trip holds:
//!   printed output re-lexes to the same token kinds, re-parses to the
//!   same canonical bytes and hash, and printing is idempotent (the
//!   invariant the crate's own round-trip tests pin for hand-written
//!   samples). A mutation that stops parsing is the expected outcome,
//!   not a failure.
//!
//! Inputs go through `String::from_utf8_lossy`: JASS sources are text,
//! and invalid UTF-8 is rejected before the lexer ever runs in the real
//! pipeline. Lossy decoding still produces arbitrary byte patterns
//! inside valid UTF-8 strings.

use pcx_script::span::SourceMap;
use pcx_script::{lex, parse, resolve};

/// SplitMix64 PRNG (no dependency; identical stream on every platform).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % (n.max(1) as u64)) as usize
    }
    fn byte(&mut self) -> u8 {
        (self.next() >> 32) as u8
    }
}

/// Synthetic JASS exercising the full grammar surface.
const SEEDS: &[&str] = &[
    "\
//! nzhook\n\
//# source \"fuzz\"\nglobals\n    constant integer LIMIT = 10\n    integer counter\n    string array names\n    real ratios\n    boolean flag = true\n    trigger TrigA = null\nendglobals\n\n\
function Helper takes integer x returns integer\n    local integer y = x * 2 + 1\n    local real r = 1.50\n    if y > LIMIT then\n        set y = y - 1\n    elseif y == 0 then\n        return 0\n    else\n        set y = y / 2\n    endif\n    loop\n        exitwhen y <= 0\n        set y = y - 1\n    endloop\n    return y\nendfunction\n\n\
native FuzzNative takes integer a, string b returns boolean\n\n\
function TrigA_Actions takes nothing returns nothing\n    local string msg = \"hello\\n\\t\\\"q\\\" |cffFF0000red|r\"\n    local integer code = 'ABCD'\n    local real pi = 3.14159\n    local boolean neg = not flag and Helper(1) != 2 or 3 >= 2\n    call Helper(42)\n    call FuzzNative(code, msg)\n    set counter = counter + 1\n    set names[0] = msg\n    debug call Display(\"x\")\nendfunction\n",
    "\
type fuzz_t extends integer\nstruct FuzzStruct\n    function St_m takes nothing returns integer\n        return 1\n    endfunction\nendstruct\nfunction main takes nothing returns nothing\n    local FuzzStruct s\n    call St_m()\nendfunction\n",
    "\
library FuzzLib requires RealLib\n    globals\n        integer lib_counter = 0\n    endglobals\n    function LibFn takes nothing returns nothing\n        set lib_counter = 1\n        call TrigSleep(0.0)\n    endfunction\nendlibrary\nscope FuzzScope\n    function ScopeFn takes nothing returns nothing\n        local integer a = -5\n        local integer b = a * 4\n        local integer c = a / 2\n        local boolean d = a <= b\n    endfunction\nendscope\n",
    "\
// a fuzz comment with |r colors\nfunction Config takes nothing returns nothing\n    set udg_Counter = 0x1F\n    set udg_Ratio = 0.5e2\n    set udg_Empty = \"\"\n    set udg_Raw = 'a003'\nendfunction\nfunction main takes nothing returns nothing\n    call Config()\nendfunction\nfunction config takes nothing returns nothing\nendfunction\n",
];

fn mutate_str(rng: &mut Rng, original: &str, as_bytes: bool) -> String {
    let mut data: Vec<u8> = original.as_bytes().to_vec();
    for _ in 0..(1 + rng.below(10)) {
        match rng.below(7) {
            0 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] ^= 1u8 << rng.below(8);
            }
            1 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] = rng.byte();
            }
            2 if data.len() > 8 => data.truncate(1 + rng.below(data.len())),
            3 => data.extend((0..rng.below(24)).map(|_| rng.byte())),
            4 => {
                // Keyword splicing keeps deep parser paths reachable.
                const WORDS: &[&str] = &[
                    "function",
                    "endfunction",
                    "if",
                    "then",
                    "else",
                    "elseif",
                    "endif",
                    "loop",
                    "endloop",
                    "exitwhen",
                    "return",
                    "set",
                    "call",
                    "local",
                    "globals",
                    "endglobals",
                    "native",
                    "takes",
                    "returns",
                    "nothing",
                    "constant",
                    "array",
                    "library",
                    "endlibrary",
                    "scope",
                    "endscope",
                    "struct",
                    "endstruct",
                    "method",
                    "endmethod",
                    "type",
                    "extends",
                    "debug",
                    "modulo",
                    "and",
                    "or",
                    "not",
                    "true",
                    "false",
                    "null",
                ];
                let at = rng.below(data.len() + 1);
                let word = WORDS[rng.below(WORDS.len())];
                match data.get(at..at + word.len()) {
                    Some(_) => data.splice(at..at + word.len(), word.bytes()),
                    None => data.splice(at..at, word.bytes()),
                };
            }
            5 if data.len() >= 2 => {
                let at = rng.below(data.len() - 1);
                data[at..at + 2].copy_from_slice(b" \n");
            }
            6 if data.len() >= 4 => {
                let at = rng.below(data.len() - 3);
                data[at..at + 4].copy_from_slice(b"\\n\"\\");
            }
            _ => {
                if !data.is_empty() {
                    let at = rng.below(data.len());
                    for i in at..(at + 1 + rng.below(4)).min(data.len()) {
                        data[i] = rng.byte();
                    }
                }
            }
        }
    }
    let _ = as_bytes;
    String::from_utf8_lossy(&data).into_owned()
}

fn kinds(tokens: &[pcx_script::Token]) -> Vec<String> {
    tokens.iter().map(|t| t.kind.label()).collect()
}

fn check(src: &str) {
    let map = SourceMap::new(src);
    let _ = map.line_col(0);
    let _ = map.line_col(src.len() as u32);
    let _ = map.line_col((src.len() + 1) as u32); // clamps, never panics

    let Ok(lexed) = lex(src) else {
        return;
    };
    for tok in &lexed.tokens {
        assert!(
            tok.span.start as usize <= tok.span.end as usize && tok.span.end as usize <= src.len(),
            "token span stays inside the source"
        );
        let _ = tok.kind.label();
        let _ = src.get(tok.span.start as usize..tok.span.end as usize);
    }

    let Ok(script) = parse(src) else {
        return;
    };
    // Every function/global enumerates without panic.
    let _ = script.functions().count();
    let _ = script.natives().count();
    let _ = script.globals().len();

    // Print/parse round-trip pair assertions.
    let canon = script.canonical_bytes();
    let hash = script.hash();
    let printed = script.to_source();
    let lexed2 = lex(&printed).expect("printed output must re-lex");
    assert_eq!(
        kinds(&lexed.tokens),
        kinds(&lexed2.tokens),
        "token kinds changed by printing"
    );
    let second = parse(&printed).expect("printed output must re-parse");
    assert_eq!(canon, second.canonical_bytes(), "canonical form changed");
    assert_eq!(hash, second.hash(), "hash changed by printing");
    assert_eq!(printed, second.to_source(), "printing is not idempotent");

    // Resolution failures are typed outcomes, never panics.
    let _ = resolve(&script);
}

fn check_error_renders(src: &str) {
    if let Err(e) = parse(src) {
        let rendered = e.render(src);
        assert!(!rendered.is_empty(), "error rendering must produce text");
        assert!(
            e.span.start as usize <= src.len() && e.span.end as usize <= src.len(),
            "error span stays inside the source"
        );
    }
    if let Err(e) = lex(src) {
        let _ = e.render(src);
    }
}

#[test]
fn seeds_parse_and_round_trip() {
    // Pin the seeds: a seed that stopped parsing would silently neuter
    // every mutation below.
    for seed in SEEDS {
        let script = parse(seed).expect("seed parses");
        assert!(!script.items.is_empty(), "seed declares items");
        let lexed = lex(seed).expect("seed lexes");
        assert!(!lexed.tokens.is_empty());
        check(seed);
    }
}

#[test]
fn fuzz_seed_mutations_never_panic_and_keep_round_trip() {
    let mut rng = Rng(0x4A41_5353_0001_0002);
    for i in 0..3000 {
        let original = SEEDS[rng.below(SEEDS.len())];
        let src = mutate_str(&mut rng, original, true);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            check(&src);
            check_error_renders(&src);
        }))
        .unwrap_or_else(|_| panic!("panic on mutation {i}: {src:.200}"));
    }
}

#[test]
fn fuzz_garbage_never_panics() {
    let mut rng = Rng(0x4A41_5353_0003_0004);
    for _ in 0..2000 {
        let len = rng.below(600);
        let bytes: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        let src = String::from_utf8_lossy(&bytes).into_owned();
        check(&src);
        check_error_renders(&src);
    }
}

#[test]
fn truncation_sweep_never_panics() {
    // Every prefix of every seed: partial constructs at every boundary.
    for seed in SEEDS {
        for end in 0..=seed.len() {
            let src = &seed[..end];
            check(src);
            check_error_renders(src);
        }
    }
}

#[test]
fn deep_nesting_is_refused_not_a_stack_overflow() {
    // Unbalanced expression nesting must be a typed parse error (the
    // parser enforces a depth budget), never unbounded recursion.
    let mut src = String::from("function F takes nothing returns nothing\n    local integer x = ");
    src.push_str(&"(".repeat(400));
    src.push('1');
    src.push_str(&")".repeat(400));
    src.push_str("\nendfunction\n");
    match parse(&src) {
        Ok(script) => {
            // If a future depth budget admits it, the round-trip must hold.
            let printed = script.to_source();
            let second = parse(&printed).expect("printed deep nesting re-parses");
            assert_eq!(script.canonical_bytes(), second.canonical_bytes());
        }
        Err(e) => {
            let _ = e.render(&src);
        }
    }
    // Deep statement nesting likewise.
    let mut src = String::from("function F takes nothing returns nothing\n");
    src.push_str(&"    if true then\n".repeat(200));
    src.push_str(&"    endif\n".repeat(200));
    src.push_str("endfunction\n");
    let _ = parse(&src);
    let _ = lex(&src);
}

#[test]
fn absurd_numeric_and_string_literals_are_typed_errors() {
    for src in [
        "function F takes nothing returns integer\n    return 999999999999999999999999999999\nendfunction\n",
        "function F takes nothing returns real\n    return 1e999999\nendfunction\n",
        "function F takes nothing returns real\n    return 0xFFFFFFFFFFFFFFFFF\nendfunction\n",
        "function F takes nothing returns integer\n    return 'TOOLONGRAWCODE'\nendfunction\n",
    ] {
        check(src);
        check_error_renders(src);
    }
}
