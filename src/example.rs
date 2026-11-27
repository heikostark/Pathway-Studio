//! Built-in example models.

use pathwaykit::{Compartment, Entity, EntityKind, Pathway, Reaction, Result, StoichRef};

fn rxn(id: &str, name: &str, reversible: bool, from: &[(&str, f64)], to: &[(&str, f64)], lb: Option<f64>, ub: Option<f64>) -> Reaction {
    let mut r = Reaction::new(id, reversible);
    r.name = name.into();
    r.reactants = from.iter().map(|(e, s)| StoichRef::new(*e, *s)).collect();
    r.products = to.iter().map(|(e, s)| StoichRef::new(*e, *s)).collect();
    r.lower_bound = lb;
    r.upper_bound = ub;
    r
}

/// A → B → C with a bypass A → C (the pathwaykit quick-start model).
pub fn toy_network() -> Result<Pathway> {
    let mut p = Pathway::new("toy", "Toy network");
    p.add_compartment(Compartment { id: "c".into(), name: "cytosol".into(), size: None })?;
    for id in ["A", "B", "C"] {
        let mut e = Entity::new(id, id, EntityKind::Compound);
        e.compartment = Some("c".into());
        p.add_entity(e)?;
    }
    p.add_entity(Entity::new("g1", "gene 1", EntityKind::Gene))?;
    p.add_reaction(rxn("EX_A", "A uptake", false, &[], &[("A", 1.0)], None, Some(10.0)))?;
    let mut r1 = rxn("R1", "A to B", false, &[("A", 1.0)], &[("B", 1.0)], None, Some(1000.0));
    r1.gene_rule = Some("g1".into());
    p.add_reaction(r1)?;
    p.add_reaction(rxn("R2", "B to C", false, &[("B", 1.0)], &[("C", 1.0)], None, Some(1000.0)))?;
    p.add_reaction(rxn("R3", "A to C (bypass)", false, &[("A", 1.0)], &[("C", 1.0)], None, Some(4.0)))?;
    p.add_reaction(rxn("EX_C", "C export", false, &[("C", 1.0)], &[], None, Some(1000.0)))?;
    p.set_objective("EX_C")?;
    p.validate()?;
    Ok(p)
}

/// A small glycolysis-like model with isozymes, a bypass, a reversible step and a biomass sink.
pub fn glycolysis_toy() -> Result<Pathway> {
    let mut p = Pathway::new("glyc", "Glycolysis (toy model)");
    p.add_compartment(Compartment { id: "c".into(), name: "cytosol".into(), size: None })?;
    for (id, name) in [
        ("GLC", "Glucose"),
        ("G6P", "Glucose 6-phosphate"),
        ("F6P", "Fructose 6-phosphate"),
        ("FBP", "Fructose 1,6-bisphosphate"),
        ("PYR", "Pyruvate"),
        ("LAC", "Lactate"),
        ("BIOM", "Biomass"),
    ] {
        let mut e = Entity::new(id, name, EntityKind::Compound);
        e.compartment = Some("c".into());
        p.add_entity(e)?;
    }
    for (id, name) in [
        ("hk1", "HK1"),
        ("hk2", "HK2"),
        ("pgi", "PGI"),
        ("pfk", "PFK"),
        ("ppp", "PPP enzyme"),
        ("ldh", "LDH"),
    ] {
        p.add_entity(Entity::new(id, name, EntityKind::Gene))?;
    }

    p.add_reaction(rxn("EX_GLC", "Glucose uptake", false, &[], &[("GLC", 1.0)], None, Some(10.0)))?;

    let mut hk = rxn("HK", "Hexokinase", false, &[("GLC", 1.0)], &[("G6P", 1.0)], None, Some(1000.0));
    hk.gene_rule = Some("hk1 or hk2".into());
    p.add_reaction(hk)?;

    let mut pgi = rxn("PGI", "Glucose-6-phosphate isomerase", true, &[("G6P", 1.0)], &[("F6P", 1.0)], Some(-1000.0), Some(1000.0));
    pgi.gene_rule = Some("pgi".into());
    p.add_reaction(pgi)?;

    let mut ppp = rxn("PPP", "Pentose phosphate bypass", false, &[("G6P", 1.0)], &[("F6P", 1.0)], None, Some(3.0));
    ppp.gene_rule = Some("ppp".into());
    p.add_reaction(ppp)?;

    let mut pfk = rxn("PFK", "Phosphofructokinase", false, &[("F6P", 1.0)], &[("FBP", 1.0)], None, Some(1000.0));
    pfk.gene_rule = Some("pfk".into());
    p.add_reaction(pfk)?;

    p.add_reaction(rxn("LOWER", "Lower glycolysis (lumped)", false, &[("FBP", 1.0)], &[("PYR", 2.0)], None, Some(1000.0)))?;

    let mut ldh = rxn("LDH", "Lactate dehydrogenase", false, &[("PYR", 1.0)], &[("LAC", 1.0)], None, Some(1000.0));
    ldh.gene_rule = Some("ldh".into());
    p.add_reaction(ldh)?;

    p.add_reaction(rxn("BIOMASS", "Biomass production", false, &[("PYR", 2.0)], &[("BIOM", 1.0)], None, Some(1000.0)))?;
    p.add_reaction(rxn("EX_LAC", "Lactate export", false, &[("LAC", 1.0)], &[], None, Some(1000.0)))?;
    p.add_reaction(rxn("EX_BIOM", "Biomass drain", false, &[("BIOM", 1.0)], &[], None, Some(1000.0)))?;
    p.set_objective("EX_BIOM")?;
    p.validate()?;
    Ok(p)
}
