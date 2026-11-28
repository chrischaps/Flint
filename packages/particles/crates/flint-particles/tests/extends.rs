//! An emitter that extends another (#1729): Murmuration's curves effect,
//! three emitters of 17 lines that differ in one key and an offset, read
//! the same written as one emitter and two that extend it.

use flint_particles::{
    load_effect_from_str, EmitterConfig, EmitterDef, ParticleEffect, ResolveContext,
};

const COPIES: &str = include_str!("fixtures/curves_copies.particles.toml");
const EXTENDS_FILE: &str = include_str!("fixtures/curves_extends.particles.toml");

/// The extends file with LF line ends, whatever the checkout gave it, so
/// the edits below find their lines.
fn extends_text() -> String {
    // A Windows checkout gives the fixture CRLF line ends
    EXTENDS_FILE.replace("\r\n", "\n")
}

fn load(text: &str) -> ParticleEffect {
    ParticleEffect::from_toml_str(text, "curves.particles.toml").unwrap()
}

fn configs(fx: &ParticleEffect) -> Vec<EmitterConfig> {
    fx.resolve_all().unwrap()
}

#[test]
fn curves_written_with_extends_is_the_three_copies() {
    let (copies, extends) = (load(COPIES), load(&extends_text()));
    // What plays is the same, emitter for emitter
    assert_eq!(configs(&copies), configs(&extends));
    // ...and so is what was authored, but for the link itself
    for (a, b) in copies.emitters.iter().zip(&extends.emitters) {
        let b = EmitterDef {
            extends: None,
            ..b.clone()
        };
        assert_eq!(*a, b, "{}", a.name);
    }
    assert_eq!(extends.emitters[0].extends, None);
    assert_eq!(extends.emitters[2].extends.as_deref(), Some("linear"));
    // The one key: smooth and step read the same keys another way
    let step = &configs(&extends)[2];
    assert_eq!(step.shape_offset, [1.3, 0.0, 0.0]);
    // 27 lines of TOML where there were 47
    let lines = |t: &str| {
        t.lines()
            .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            .count()
    };
    assert!(
        lines(&extends_text()) * 5 < lines(COPIES) * 3,
        "{} vs {}",
        lines(&extends_text()),
        lines(COPIES)
    );
}

#[test]
fn a_missing_base_or_a_cycle_is_a_load_error_naming_both() {
    let missing = extends_text().replace(
        "extends = \"linear\"\nshape_offset = [1.3",
        "extends = \"lineer\"\nshape_offset = [1.3",
    );
    let err = load_effect_from_str(&missing, "curves.particles.toml").unwrap_err();
    assert_eq!(
        err,
        "curves.particles.toml: emitter \"step\" extends \"lineer\", which is not an emitter \
         in this effect (did you mean `linear`?)"
    );

    let cycle = extends_text().replace(
        "name = \"linear\"\n",
        "name = \"linear\"\nextends = \"step\"\n",
    );
    let err = ParticleEffect::from_toml_str(&cycle, "curves.particles.toml").unwrap_err();
    assert_eq!(
        err,
        "curves.particles.toml: emitter \"linear\" extends \"step\", which extends \"linear\": a cycle"
    );

    let itself = extends_text().replace(
        "extends = \"linear\"\nshape_offset = [0.0",
        "extends = \"smooth\"\nshape_offset = [0.0",
    );
    let err = ParticleEffect::from_toml_str(&itself, "fx").unwrap_err();
    assert_eq!(err, "fx: emitter \"smooth\" extends itself");
}

#[test]
fn a_bad_key_is_said_once_at_the_emitter_that_writes_it() {
    let bad = extends_text().replace("lifetime = 4.0", "lifetime = \"long\"\nspeeed = 1.0");
    let err = ParticleEffect::from_toml_str(&bad, "fx").unwrap_err();
    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.len(), 2, "{err}");
    assert!(
        lines
            .iter()
            .all(|l| l.starts_with("fx: emitter \"linear\"")),
        "{err}"
    );
    assert!(err.contains("speeed"), "{err}");
    assert!(err.contains("lifetime"), "{err}");

    // An extending emitter's own bad key is its own
    let bad = extends_text().replace(
        "color = { interp = \"step\" }",
        "color = { interp = \"stepped\" }",
    );
    let err = ParticleEffect::from_toml_str(&bad, "fx").unwrap_err();
    assert!(err.starts_with("fx: emitter \"step\" color"), "{err}");
}

#[test]
fn saved_it_writes_only_what_differs_from_the_base() {
    let fx = load(&extends_text());
    let text = fx.to_toml_string().unwrap();
    assert_eq!(load(&text), fx, "{text}");
    // The two that extend say their base, their offset and their interp
    let step = text.split("[[emitters]]").nth(3).unwrap();
    assert!(step.contains("extends = \"linear\""), "{step}");
    assert!(step.contains("shape_offset"), "{step}");
    assert!(step.contains("interp = \"step\""), "{step}");
    for inherited in ["emission_rate", "lifetime", "alpha", "keys", "speed_curve"] {
        assert!(!step.contains(inherited), "{inherited} in {step}");
    }
    // An effect with no `extends` is written as it always was
    let copies = load(COPIES);
    assert_eq!(
        copies.to_toml_string().unwrap(),
        toml::to_string_pretty(&copies).unwrap()
    );
}

#[test]
fn an_edit_of_the_base_reaches_what_its_children_inherit() {
    let before = load(&extends_text());
    let mut fx = before.clone();
    fx.emitters[0].emission_rate = 12.0;
    fx.emitters[0].shape_offset = [-2.0, 0.0, 0.0];
    if let Some(flint_particles::CurveDef::Keys { interp, .. }) = &mut fx.emitters[0].color {
        *interp = flint_particles::Interp::Step;
    }
    fx.follow_bases(&before);
    for child in &fx.emitters[1..] {
        // Inherited: follows
        assert_eq!(child.emission_rate, 12.0, "{}", child.name);
        // Its own: stays
        assert_ne!(child.shape_offset, [-2.0, 0.0, 0.0], "{}", child.name);
    }
    // smooth's colour interp is its own; its keys followed nothing new
    let interp = |em: &EmitterDef| match &em.color {
        Some(flint_particles::CurveDef::Keys { interp, .. }) => *interp,
        _ => panic!(),
    };
    assert_eq!(interp(&fx.emitters[1]), flint_particles::Interp::Smooth);
    // Saved and read back, the file says the same
    let text = fx.to_toml_string().unwrap();
    assert_eq!(configs(&load(&text)), configs(&fx));

    // A base deleted: its children keep their values and extend nothing
    let before = fx.clone();
    fx.emitters.remove(0);
    fx.follow_bases(&before);
    assert!(fx.emitters.iter().all(|e| e.extends.is_none()));
    assert_eq!(fx.emitters[0].emission_rate, 12.0);
    fx.validate().unwrap();
}

#[test]
fn an_inline_emitter_has_nothing_to_extend() {
    let table: toml::Table = toml::from_str("extends = \"flames\"\nemission_rate = 5.0").unwrap();
    let problems = EmitterDef::problems(&table);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].key.as_deref(), Some("extends"));
    let def = EmitterDef::from_component(&table).unwrap();
    assert!(def.resolve(ResolveContext::inline()).is_err());
}
