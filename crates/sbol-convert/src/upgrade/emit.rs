//! The emission and synthesis half of the conversion engine: collapsing
//! SequenceAnnotations, synthesizing Interfaces and MapsTo decompositions,
//! emitting backport metadata, and inferring Location sequences. Pairs with
//! the preflight/handler half in [`super::engine`].

use super::*;

impl<'a> Engine<'a> {
    /// Handles the SA-with-component collapse. When a SequenceAnnotation
    /// references a `sbol2:component`, the SA shell is discarded and its
    /// Locations migrate onto that SubComponent. Returns `true` when the
    /// triple was consumed by this rule; the caller then skips its default
    /// predicate handling.
    pub(super) fn preserve_collapsed_sa_metadata(
        &mut self,
        triple: &Triple,
        target_subcomponent: &str,
    ) {
        let predicate = triple.predicate.as_str();
        // SBOL 2 predicates on the collapsed shell (and its rdf:type) have no
        // SBOL 3 home once the SequenceAnnotation is gone, and are dropped.
        // Foreign-namespace annotations (dcterms, custom extensions) migrate
        // onto the replacement SubComponent so they survive.
        if predicate.starts_with(v2::SBOL2_NS) || predicate == v3::RDF_TYPE {
            return;
        }

        let subject = Resource::Iri(Iri::new_unchecked(
            self.identity.rewrite_iri(target_subcomponent).to_owned(),
        ));
        // dcterms:title / dcterms:description convert to sbol3:name /
        // sbol3:description, matching the top-level handling in `handle_triple`.
        let predicate_iri = match predicate {
            v2::DCTERMS_TITLE => Iri::from_static(v3::SBOL_NAME),
            v2::DCTERMS_DESCRIPTION => Iri::from_static(v3::SBOL_DESCRIPTION),
            _ => triple.predicate.clone(),
        };
        self.output_triples.push(Triple {
            subject,
            predicate: predicate_iri,
            object: self.identity.rewrite_term(&triple.object),
        });
    }

    pub(super) fn try_collapse_sa_triple(&mut self, triple: &Triple) -> bool {
        let predicate = triple.predicate.as_str();
        let subject_iri = match triple.subject.as_iri() {
            Some(iri) => iri.as_str(),
            None => return false,
        };

        // Drop the parent CD's `sbol2:sequenceAnnotation` triple if it
        // points at a collapsed SA. The SubComponent is already attached as
        // a feature via the CD's own `sbol2:component` triple.
        if predicate == v2::SBOL2_SEQUENCE_ANNOTATION_PROP
            && let Some(target_iri) = triple.object.as_iri()
            && self.sa_to_subcomponent.contains_key(target_iri.as_str())
        {
            return true;
        }

        // Everything that follows acts on triples whose subject IS the
        // collapsed SA shell.
        let target_subcomponent = match self.sa_to_subcomponent.get(subject_iri) {
            Some(target) => target.clone(),
            None => return false,
        };

        // Redirect Location triples onto the SubComponent under the SBOL 3
        // `hasLocation` predicate.
        if predicate == v2::SBOL2_LOCATION_PROP {
            let new_subject = Resource::Iri(Iri::new_unchecked(
                self.identity.rewrite_iri(&target_subcomponent).to_owned(),
            ));
            let object = self.identity.rewrite_term(&triple.object);
            self.output_triples.push(Triple {
                subject: new_subject,
                predicate: Iri::from_static(v3::SBOL_HAS_LOCATION),
                object,
            });
            return true;
        }

        // Stamp the original SequenceAnnotation identity on the SubComponent
        // so a downgrade can restore the SA's displayId. The SA's own
        // displayId triple is consumed here (the SubComponent keeps its own).
        if predicate == v2::SBOL2_DISPLAY_ID {
            if self.options.preserve_backport {
                let new_subject = Resource::Iri(Iri::new_unchecked(
                    self.identity.rewrite_iri(&target_subcomponent).to_owned(),
                ));
                let sa_identity = Resource::Iri(Iri::new_unchecked(subject_iri.to_owned()));
                self.output_triples.push(Triple {
                    subject: new_subject.clone(),
                    predicate: Iri::from_static(
                        v2::BACKPORT_SBOL2_ORIGINAL_SEQUENCE_ANNOTATION_URI,
                    ),
                    object: Term::Resource(sa_identity.clone()),
                });
                // The SubComponent also records the SequenceAnnotation as an
                // original SBOL 2 identity, alongside its own (stamped when
                // the SubComponent's type triple is converted).
                self.output_triples.push(Triple {
                    subject: new_subject,
                    predicate: Iri::from_static(v2::BACKPORT_SBOL2_ORIGINAL_URI),
                    object: Term::Resource(sa_identity),
                });
            }
            return true;
        }

        // `sbol2:component` itself is consumed by the collapse. The
        // resulting SubComponent is reached through the parent CD's own
        // `sbol2:component` triple, so we don't emit any successor here.
        if predicate == v2::SBOL2_COMPONENT_PROP {
            return true;
        }

        // Every other triple on the SA shell is preserved on the
        // replacement SubComponent under an encoded backport predicate.
        // The SA no longer exists in the SBOL 3 graph, and replaying the
        // original predicate directly would leave an orphan subject.
        self.preserve_collapsed_sa_metadata(triple, &target_subcomponent);
        true
    }

    /// Rewrites object values when the predicate carries a known enumerated
    /// SBOL 2 vocabulary value.
    pub(super) fn rewrite_value(&self, subject: &str, predicate_str: &str, object: &Term) -> Term {
        let iri = match object.as_iri() {
            Some(iri) => iri.as_str(),
            None => return object.clone(),
        };

        let mapped = match predicate_str {
            v2::SBOL2_ORIENTATION => values::map_orientation(iri),
            v2::SBOL2_ENCODING => values::map_encoding(iri),
            v2::SBOL2_RESTRICTION => values::map_restriction(iri),
            v2::SBOL2_OPERATOR => values::map_operator(iri),
            v2::SBOL2_STRATEGY => values::map_strategy(iri),
            v2::SBOL2_ROLE_INTEGRATION => values::map_role_integration(iri),
            _ => None,
        };

        if let Some(v3_iri) = mapped {
            return Term::Resource(Resource::Iri(Iri::new_unchecked(v3_iri)));
        }

        // Ontology terms are canonicalized to their SBOL 3 spelling. Which
        // ontology applies depends on the field, and `role`/`type` are shared
        // across entity kinds, so the subject's SBOL 2 type disambiguates: an
        // Interaction's `type` and a Participation's `role` are SBO terms; a
        // Component's `role` is an SO term and its `type` a BioPAX/SO term.
        let subject_type = self.typed_subjects.get(subject).map(String::as_str);
        let converted = match predicate_str {
            v2::SBOL2_TYPE => match subject_type {
                Some(v2::SBOL2_INTERACTION) => Some(crate::uri::convert_sbo_2_to_3(iri)),
                _ => Some(
                    values::map_biopax_type(iri)
                        .map(str::to_owned)
                        .unwrap_or_else(|| crate::uri::component_type_2_to_3(iri)),
                ),
            },
            v2::SBOL2_ROLE => match subject_type {
                Some(v2::SBOL2_PARTICIPATION) => Some(crate::uri::convert_sbo_2_to_3(iri)),
                _ => Some(crate::uri::convert_so_2_to_3(iri)),
            },
            v2::SBOL2_FRAMEWORK => Some(crate::uri::convert_sbo_2_to_3(iri)),
            v2::SBOL2_LANGUAGE => Some(crate::uri::convert_edam_2_to_3(iri)),
            _ => None,
        };

        match converted {
            Some(v3_iri) => Term::Resource(Resource::Iri(Iri::new_unchecked(v3_iri))),
            None => object.clone(),
        }
    }

    /// Types each PROV, OM, or custom-class object as an SBOL 3 `TopLevel`
    /// or `Identified` (SBOL 3.1.0 §6.11): top-level PROV/OM classes and
    /// GenericTopLevels are TopLevels, everything else is Identified.
    fn emit_extension_markers(&mut self) {
        let mut markers: std::collections::BTreeMap<String, &'static str> =
            std::collections::BTreeMap::new();
        let mut subjects: Vec<&String> = self.extension_objects.iter().collect();
        subjects.sort();
        for subject in subjects {
            let canonical = self.identity.rewrite_iri(subject).to_owned();
            let top_level = self
                .typed_subjects
                .get(subject)
                .is_some_and(|t| is_extension_top_level(t))
                || self.generic_top_levels.contains(&canonical);
            markers.entry(canonical).or_insert(if top_level {
                v3::SBOL_TOP_LEVEL_CLASS
            } else {
                v3::SBOL_IDENTIFIED_CLASS
            });
        }
        for (canonical, marker) in markers {
            self.output_triples.push(Triple {
                subject: Resource::Iri(Iri::new_unchecked(canonical)),
                predicate: Iri::from_static(v3::RDF_TYPE),
                object: Term::Resource(Resource::Iri(Iri::from_static(marker))),
            });
        }
    }

    pub(super) fn emit_synthesized_triples(&mut self) {
        // Subjects are visited in IRI order so the warnings and synthesized
        // triples come out in the same order on every run.
        let mut typed_subjects: Vec<(String, String)> = self
            .typed_subjects
            .iter()
            .map(|(iri, ty)| (iri.clone(), ty.clone()))
            .collect();
        typed_subjects.sort();
        for (sbol2_iri, sbol2_type) in &typed_subjects {
            if !is_top_level_sbol2(sbol2_type) {
                continue;
            }

            let canonical = self.identity.rewrite_iri(sbol2_iri).to_owned();
            if self.namespaced_subjects.contains(&canonical) {
                continue;
            }
            self.namespaced_subjects.insert(canonical.clone());

            let namespace = match self.identity.namespace_for(&canonical) {
                Some(ns) => Some(ns.to_owned()),
                None => self.fallback_namespace(sbol2_iri),
            };

            if let Some(namespace) = namespace {
                self.output_triples.push(Triple {
                    subject: Resource::Iri(Iri::new_unchecked(canonical)),
                    predicate: Iri::from_static(v3::SBOL_HAS_NAMESPACE),
                    object: Term::Resource(Resource::Iri(Iri::new_unchecked(namespace))),
                });
            }
        }

        // Custom-typed (GenericTopLevel) subjects are SBOL 3 top-levels and
        // need `hasNamespace` too. Their canonical IRI is already computed;
        // derive the namespace the same way as for typed top-levels.
        let mut generic_top_levels: Vec<String> = self.generic_top_levels.iter().cloned().collect();
        generic_top_levels.sort();
        for canonical in generic_top_levels {
            if self.namespaced_subjects.contains(&canonical) {
                continue;
            }
            self.namespaced_subjects.insert(canonical.clone());
            let namespace = match self.identity.namespace_for(&canonical) {
                Some(ns) => Some(ns.to_owned()),
                None => self.fallback_namespace(&canonical),
            };
            if let Some(namespace) = namespace {
                self.output_triples.push(Triple {
                    subject: Resource::Iri(Iri::new_unchecked(canonical)),
                    predicate: Iri::from_static(v3::SBOL_HAS_NAMESPACE),
                    object: Term::Resource(Resource::Iri(Iri::new_unchecked(namespace))),
                });
            }
        }

        self.emit_extension_markers();
        self.infer_location_sequences();
        self.preserve_unrepresentable_locations();
        self.synthesize_mapsto_decomposition();
        self.synthesize_interfaces();
    }

    /// Synthesizes an `sbol3:Interface` on each Component that has at least
    /// one directional FunctionalComponent, or at least one public
    /// direction-none FunctionalComponent. The Interface lists input / output
    /// / nondirectional SubComponents per sbolgraph's mapping:
    /// `in` → input, `out` → output, `inout` and public+`none` →
    /// nondirectional.
    pub(super) fn synthesize_interfaces(&mut self) {
        let mut by_top_level: HashMap<String, Vec<(String, FcDirection)>> = HashMap::new();
        for (fc_iri, direction) in self.fc_directions.clone() {
            let top_v2 = self.owning_top_level(&fc_iri);
            by_top_level
                .entry(top_v2)
                .or_default()
                .push((fc_iri, direction));
        }

        for (top_v2, fcs) in by_top_level {
            let top_v3 = self.identity.rewrite_iri(&top_v2).to_owned();
            let (interface_display_id, interface_iri) =
                next_available_child_iri(&top_v3, "Interface1", &mut self.used_iris);
            let interface_resource = Resource::Iri(Iri::new_unchecked(interface_iri.clone()));

            self.output_triples.push(Triple {
                subject: interface_resource.clone(),
                predicate: Iri::from_static(v3::RDF_TYPE),
                object: Term::Resource(Resource::Iri(Iri::new_unchecked(v3::SBOL_INTERFACE_CLASS))),
            });
            self.output_triples.push(Triple {
                subject: interface_resource.clone(),
                predicate: Iri::from_static(v3::SBOL_DISPLAY_ID),
                object: Term::Literal(sbol_rdf::Literal::simple(interface_display_id)),
            });

            for (fc_iri, direction) in fcs {
                let fc_v3 = self.identity.rewrite_iri(&fc_iri).to_owned();
                let fc_term = Term::Resource(Resource::Iri(Iri::new_unchecked(fc_v3.clone())));
                let predicates: &[&'static str] = match direction {
                    FcDirection::Input => &[v3::SBOL_INPUT],
                    FcDirection::Output => &[v3::SBOL_OUTPUT],
                    FcDirection::Inout => &[v3::SBOL_NONDIRECTIONAL],
                };
                for predicate in predicates {
                    self.output_triples.push(Triple {
                        subject: interface_resource.clone(),
                        predicate: Iri::from_static(predicate),
                        object: fc_term.clone(),
                    });
                }
            }

            self.output_triples.push(Triple {
                subject: Resource::Iri(Iri::new_unchecked(top_v3)),
                predicate: Iri::from_static(v3::SBOL_HAS_INTERFACE),
                object: Term::Resource(interface_resource),
            });
            self.report.counts.interfaces_synthesized += 1;
        }
    }

    /// Decomposes each SBOL 2 MapsTo into an SBOL 3 ComponentReference and a
    /// Constraint, both attached to the enclosing top-level Component.
    ///
    /// Each MapsTo gets a fresh `{top_level}/{display_id}` ComponentReference
    /// IRI and a `{top_level}/{display_id}_constraint` Constraint IRI.
    /// SBOL 2 MapsTos under different carriers (Modules / FunctionalComponents)
    /// that share an enclosing top-level can collide on `displayId`; the
    /// engine numbers any subsequent collisions (`{display_id}_2`, `_3`, …)
    /// so each pair keeps a distinct identity under the same top-level.
    pub(super) fn synthesize_mapsto_decomposition(&mut self) {
        let mapstos: Vec<(String, MapsToInfo)> = self
            .mapsto_info
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // Sorted iteration keeps numbering deterministic across runs.
        let mut mapstos = mapstos;
        mapstos.sort_by(|a, b| a.0.cmp(&b.0));
        for (mapsto_iri, info) in mapstos {
            let carrier = match self.owned_by.get(&mapsto_iri).cloned() {
                Some(c) => c,
                None => {
                    self.report.push(UpgradeWarning::UnresolvedMapsTo {
                        mapsto: mapsto_iri.clone(),
                        side: MapsToSide::Carrier,
                    });
                    continue;
                }
            };
            let top_level_v2 = self.owning_top_level(&carrier);
            let top_level = self.identity.rewrite_iri(&top_level_v2).to_owned();
            let carrier_v3 = self.identity.rewrite_iri(&carrier).to_owned();

            let local = match info.local.as_ref() {
                Some(l) => self.identity.rewrite_iri(l).to_owned(),
                None => {
                    self.report.push(UpgradeWarning::UnresolvedMapsTo {
                        mapsto: mapsto_iri.clone(),
                        side: MapsToSide::Local,
                    });
                    continue;
                }
            };
            let remote = match info.remote.as_ref() {
                Some(r) => self.identity.rewrite_iri(r).to_owned(),
                None => {
                    self.report.push(UpgradeWarning::UnresolvedMapsTo {
                        mapsto: mapsto_iri.clone(),
                        side: MapsToSide::Remote,
                    });
                    continue;
                }
            };

            // ComponentReference must be a direct child of the enclosing
            // Component per SBOL 3 IRI compliance (sbol3-10104). The MapsTo's
            // original IRI lives under the carrier (Module/FC), so we
            // synthesize a fresh IRI under the top-level Component using the
            // MapsTo's displayId (or its IRI's last path segment as a
            // fallback).
            let base_display_id = info
                .display_id
                .clone()
                .unwrap_or_else(|| last_path_segment(&mapsto_iri).to_owned());
            // The ComponentReference keeps the MapsTo's displayId; the paired
            // Constraint takes the next `Constraint<N>` name on the Component,
            // matching the reference converter.
            let (cref_display_id, cref_iri) =
                next_available_child_iri(&top_level, &base_display_id, &mut self.used_iris);
            let (constraint_display_id, constraint_iri) =
                next_available_constraint_iri(&top_level, &mut self.used_iris);

            self.emit_component_reference(
                &top_level,
                &cref_iri,
                &cref_display_id,
                &carrier_v3,
                &remote,
                &mapsto_iri,
            );

            // Per SBOL 3.1.0 §10.2 the (subject, object, restriction) shape
            // of the Constraint is keyed on the MapsTo refinement:
            //   useLocal        → subject=SubComponent, object=CRef,        restriction=replaces
            //   useRemote       → subject=CRef,         object=SubComponent, restriction=replaces
            //   verifyIdentical → subject=CRef,         object=SubComponent, restriction=verifyIdentical
            //   merge           → handled as useRemote (merge was never well-defined and was removed)
            // Unknown refinements fall back to verifyIdentical with the CRef
            // in subject position, and warn so callers can see the coercion.
            let refinement_kind = match info.refinement.as_deref() {
                Some(v2::SBOL2_REFINEMENT_USE_LOCAL) => RefinementShape::UseLocal,
                Some(v2::SBOL2_REFINEMENT_USE_REMOTE) | Some(v2::SBOL2_REFINEMENT_MERGE) => {
                    RefinementShape::UseRemote
                }
                Some(v2::SBOL2_REFINEMENT_VERIFY_IDENTICAL) | None => {
                    RefinementShape::VerifyIdentical
                }
                Some(other) => {
                    self.report.push(UpgradeWarning::UnsupportedRefinement {
                        mapsto: mapsto_iri.clone(),
                        refinement: other.to_owned(),
                    });
                    RefinementShape::VerifyIdentical
                }
            };
            let (subject_iri, object_iri, restriction) = match refinement_kind {
                RefinementShape::UseLocal => (&local, &cref_iri, v3::SBOL_REPLACES),
                RefinementShape::UseRemote => (&cref_iri, &local, v3::SBOL_REPLACES),
                RefinementShape::VerifyIdentical => (&cref_iri, &local, v3::SBOL_VERIFY_IDENTICAL),
            };

            self.emit_constraint(
                &top_level,
                &constraint_iri,
                &constraint_display_id,
                subject_iri,
                object_iri,
                restriction,
            );
            self.report.counts.mapstos_decomposed += 1;
        }
    }

    pub(super) fn emit_component_reference(
        &mut self,
        top_level: &str,
        cref_iri: &str,
        display_id: &str,
        in_child_of: &str,
        refers_to: &str,
        original_mapsto: &str,
    ) {
        let cref_resource = Resource::Iri(Iri::new_unchecked(cref_iri.to_owned()));
        let top_resource = Resource::Iri(Iri::new_unchecked(top_level.to_owned()));

        // The ComponentReference stands in for the original SBOL 2 MapsTo;
        // record that identity so tooling can trace it back.
        if self.options.preserve_backport {
            self.output_triples.push(Triple {
                subject: cref_resource.clone(),
                predicate: Iri::from_static(v2::BACKPORT_SBOL2_ORIGINAL_URI),
                object: Term::Resource(Resource::Iri(Iri::new_unchecked(
                    original_mapsto.to_owned(),
                ))),
            });
        }

        self.output_triples.push(Triple {
            subject: cref_resource.clone(),
            predicate: Iri::from_static(v3::RDF_TYPE),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(
                v3::SBOL_COMPONENT_REFERENCE_CLASS,
            ))),
        });
        self.output_triples.push(Triple {
            subject: cref_resource.clone(),
            predicate: Iri::from_static(v3::SBOL_DISPLAY_ID),
            object: Term::Literal(sbol_rdf::Literal::simple(display_id)),
        });
        self.output_triples.push(Triple {
            subject: cref_resource.clone(),
            predicate: Iri::from_static(v3::SBOL_IN_CHILD_OF),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(in_child_of.to_owned()))),
        });
        self.output_triples.push(Triple {
            subject: cref_resource.clone(),
            predicate: Iri::from_static(v3::SBOL_REFERS_TO),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(refers_to.to_owned()))),
        });
        self.output_triples.push(Triple {
            subject: top_resource,
            predicate: Iri::from_static(v3::SBOL_HAS_FEATURE),
            object: Term::Resource(cref_resource),
        });
    }

    pub(super) fn emit_constraint(
        &mut self,
        top_level: &str,
        constraint_iri: &str,
        display_id: &str,
        subject_iri: &str,
        object_iri: &str,
        restriction: &'static str,
    ) {
        let constraint_resource = Resource::Iri(Iri::new_unchecked(constraint_iri.to_owned()));
        let top_resource = Resource::Iri(Iri::new_unchecked(top_level.to_owned()));

        self.output_triples.push(Triple {
            subject: constraint_resource.clone(),
            predicate: Iri::from_static(v3::RDF_TYPE),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(v3::SBOL_CONSTRAINT_CLASS))),
        });
        self.output_triples.push(Triple {
            subject: constraint_resource.clone(),
            predicate: Iri::from_static(v3::SBOL_DISPLAY_ID),
            object: Term::Literal(sbol_rdf::Literal::simple(display_id)),
        });
        self.output_triples.push(Triple {
            subject: constraint_resource.clone(),
            predicate: Iri::from_static(v3::SBOL_SUBJECT),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(subject_iri.to_owned()))),
        });
        self.output_triples.push(Triple {
            subject: constraint_resource.clone(),
            predicate: Iri::from_static(v3::SBOL_OBJECT),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(object_iri.to_owned()))),
        });
        self.output_triples.push(Triple {
            subject: constraint_resource.clone(),
            predicate: Iri::from_static(v3::SBOL_RESTRICTION),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(restriction.to_owned()))),
        });
        self.output_triples.push(Triple {
            subject: top_resource,
            predicate: Iri::from_static(v3::SBOL_HAS_CONSTRAINT),
            object: Term::Resource(constraint_resource),
        });
    }

    /// SBOL 3 requires every Range/Cut/EntireSequence to carry a
    /// `hasSequence` pointing at the Sequence it ranges over. SBOL 2
    /// expresses this implicitly via the parent
    /// (Range → SA → ComponentDefinition → Sequence). When the enclosing CD
    /// has exactly one sequence, we attach it; ambiguous cases (multiple
    /// sequences) are left untouched so validation can flag them.
    pub(super) fn infer_location_sequences(&mut self) {
        const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";
        // Snapshot (location, sa) pairs up front so the mutations
        // below don't fight the iterator borrow.
        let pairs: Vec<(String, String)> = self
            .location_to_sa
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // Composite CD IRI → (synthesized empty Sequence IRI, its namespace).
        let mut temp_sequences: HashMap<String, (String, Option<String>)> = HashMap::new();
        for (sbol2_location, sa) in pairs {
            let Some(cd) = self.sa_to_cd.get(&sa).cloned() else {
                continue;
            };
            let location_canonical = self.identity.rewrite_iri(&sbol2_location).to_owned();

            // An SBOL 2.2 Location.sequence carried on the location itself is
            // preserved directly; the location was not sequence-null.
            let location_sequences = self.cd_sequences.get(&sbol2_location).cloned();
            if let Some(seq) = location_sequences.and_then(|s| s.first().cloned()) {
                let sequence = self.identity.rewrite_iri(&seq).to_owned();
                self.push_location_sequence(&location_canonical, &sequence);
                continue;
            }

            // Otherwise the location's sequence is implicit in its enclosing
            // ComponentDefinition. When the CD has exactly one sequence we
            // attach it; when it has none (a composite/functional CD) we
            // synthesize an empty Sequence, exactly as the reference does, so
            // the Location still carries a `hasSequence`.
            let cd_sequences = self.cd_sequences.get(&cd).cloned().unwrap_or_default();
            let sequence = match cd_sequences.len() {
                1 => self.identity.rewrite_iri(&cd_sequences[0]).to_owned(),
                0 => {
                    let cd_canonical = self.identity.rewrite_iri(&cd).to_owned();
                    let namespace = self
                        .identity
                        .namespace_for(&cd_canonical)
                        .map(str::to_owned);
                    temp_sequences
                        .entry(cd_canonical.clone())
                        .or_insert_with(|| (format!("{cd_canonical}_seq"), namespace))
                        .0
                        .clone()
                }
                _ => {
                    self.report.push(UpgradeWarning::LocationWithoutSequence {
                        location: sbol2_location,
                        component: cd,
                        sequence_count: cd_sequences.len(),
                    });
                    continue;
                }
            };
            self.push_location_sequence(&location_canonical, &sequence);

            // The original SBOL 2 location carried no sequence of its own;
            // record that so the downgrade doesn't re-emit one.
            if self.options.preserve_backport {
                self.output_triples.push(Triple {
                    subject: Resource::Iri(Iri::new_unchecked(location_canonical)),
                    predicate: Iri::from_static(v2::BACKPORT_SBOL2_LOCATION_SEQUENCE_NULL),
                    object: Term::Literal(sbol_rdf::Literal::new(
                        "true",
                        Iri::new_unchecked(XSD_BOOLEAN),
                        None,
                    )),
                });
            }
        }

        // Emit each synthesized empty Sequence and link it to its CD.
        for (cd_canonical, (temp_iri, namespace)) in temp_sequences {
            let temp = Resource::Iri(Iri::new_unchecked(temp_iri.clone()));
            self.output_triples.push(Triple {
                subject: temp.clone(),
                predicate: Iri::from_static(v3::RDF_TYPE),
                object: Term::Resource(Resource::Iri(Iri::new_unchecked(v3::SBOL_SEQUENCE_CLASS))),
            });
            self.output_triples.push(Triple {
                subject: temp.clone(),
                predicate: Iri::from_static(v3::SBOL_DISPLAY_ID),
                object: Term::Literal(sbol_rdf::Literal::simple(
                    last_path_segment(&temp_iri).to_owned(),
                )),
            });
            self.output_triples.push(Triple {
                subject: temp.clone(),
                predicate: Iri::from_static(v3::SBOL_ENCODING),
                object: Term::Resource(Resource::Iri(Iri::new_unchecked(
                    v3::EDAM_IUPAC_DNA_RNA_ENCODING,
                ))),
            });
            if let Some(namespace) = namespace {
                self.output_triples.push(Triple {
                    subject: temp.clone(),
                    predicate: Iri::from_static(v3::SBOL_HAS_NAMESPACE),
                    object: Term::Resource(Resource::Iri(Iri::new_unchecked(namespace))),
                });
            }
            let cd = Resource::Iri(Iri::new_unchecked(cd_canonical));
            self.output_triples.push(Triple {
                subject: cd.clone(),
                predicate: Iri::from_static(v3::SBOL_HAS_SEQUENCE),
                object: Term::Resource(temp.clone()),
            });
            if self.options.preserve_backport {
                self.output_triples.push(Triple {
                    subject: cd,
                    predicate: Iri::from_static(v2::BACKPORT_SBOL3_TEMP_SEQUENCE_URI),
                    object: Term::Resource(temp),
                });
            }
        }
    }

    /// Moves each Location that a collapsed SequenceAnnotation would put on
    /// a SubComponent, but that has no valid SBOL 3 form there, into backport
    /// RDF on that SubComponent. Such a Location is a `GenericLocation`, or a
    /// `Range` whose end lies past the elements of its Sequence. The backport
    /// literal holds the Location's SBOL 2 triples, its SequenceAnnotation's
    /// triples (less its other Locations), and the parent's
    /// `sequenceAnnotation` link, so the downgrade can restore all of them.
    pub(super) fn preserve_unrepresentable_locations(&mut self) {
        if !self.options.preserve_backport {
            return;
        }
        let mut properties: HashMap<String, HashMap<String, Term>> = HashMap::new();
        for triple in &self.output_triples {
            if let Some(subject) = triple.subject.as_iri() {
                properties
                    .entry(subject.as_str().to_owned())
                    .or_default()
                    .insert(triple.predicate.as_str().to_owned(), triple.object.clone());
            }
        }

        let mut pairs: Vec<(String, String)> = self
            .location_to_sa
            .iter()
            .map(|(location, annotation)| (location.clone(), annotation.clone()))
            .collect();
        pairs.sort();
        let mut affected: HashSet<String> = HashSet::new();
        let mut backport: Vec<Triple> = Vec::new();
        for (location, annotation) in pairs {
            let Some(feature) = self.sa_to_subcomponent.get(&annotation).cloned() else {
                continue;
            };
            let canonical_location = self.identity.rewrite_iri(&location).to_owned();
            let record = properties.get(&canonical_location);
            match self.typed_subjects.get(&location).map(String::as_str) {
                Some(v2::SBOL2_GENERIC_LOCATION) => {}
                Some(v2::SBOL2_RANGE) => {
                    if !range_exceeds_sequence(record, &properties) {
                        continue;
                    }
                }
                _ => continue,
            }

            let mut lines: Vec<String> = self
                .input
                .triples()
                .iter()
                .filter(|triple| {
                    let subject = triple.subject.as_iri().map(Iri::as_str);
                    let predicate = triple.predicate.as_str();
                    let object = triple.object.as_iri().map(Iri::as_str);
                    subject == Some(location.as_str())
                        || (subject == Some(annotation.as_str())
                            && (predicate != v2::SBOL2_LOCATION_PROP
                                || object == Some(location.as_str())))
                        || (predicate == v2::SBOL2_SEQUENCE_ANNOTATION_PROP
                            && object == Some(annotation.as_str()))
                })
                .map(canonical_nt_line)
                .collect();
            lines.sort();
            lines.dedup();

            backport.push(Triple {
                subject: Resource::Iri(Iri::new_unchecked(
                    self.identity.rewrite_iri(&feature).to_owned(),
                )),
                predicate: Iri::from_static(v2::BACKPORT_SBOL2_ORIGINAL_LOCATION_RDF),
                object: Term::Literal(sbol_rdf::Literal::simple(lines.join("\n"))),
            });
            affected.insert(canonical_location);
            self.report
                .push(UpgradeWarning::LocationPreservedAsBackport { location });
        }

        if affected.is_empty() {
            return;
        }
        self.output_triples.retain(|triple| {
            let subject = triple.subject.as_iri().map(Iri::as_str);
            if subject.is_some_and(|s| affected.contains(s)) {
                return false;
            }
            !(triple.predicate.as_str() == v3::SBOL_HAS_LOCATION
                && triple
                    .object
                    .as_iri()
                    .is_some_and(|o| affected.contains(o.as_str())))
        });
        self.output_triples.extend(backport);
    }

    fn push_location_sequence(&mut self, location: &str, sequence: &str) {
        self.output_triples.push(Triple {
            subject: Resource::Iri(Iri::new_unchecked(location.to_owned())),
            predicate: Iri::from_static(v3::SBOL_HAS_SEQUENCE),
            object: Term::Resource(Resource::Iri(Iri::new_unchecked(sequence.to_owned()))),
        });
        self.report.counts.locations_with_inferred_sequence += 1;
    }

    pub(super) fn fallback_namespace(&mut self, sbol2_iri: &str) -> Option<String> {
        // URL-origin derivation is the canonical path for HTTP-style
        // IRIs; SynBioHub data takes it for every top-level. Emitting a
        // per-subject warning there drowns out the cases that genuinely
        // warrant attention (default-namespace coercion or no namespace
        // at all), so stay silent.
        if let Some(origin) = url_origin(sbol2_iri) {
            return Some(origin);
        }
        if let Some(default) = self.options.default_namespace.as_ref() {
            self.report.push(UpgradeWarning::NamespaceFallback {
                subject: sbol2_iri.to_owned(),
                source: NamespaceSource::DefaultOption,
            });
            return Some(default.as_str().to_owned());
        }
        self.report.push(UpgradeWarning::NamespaceFallback {
            subject: sbol2_iri.to_owned(),
            source: NamespaceSource::None,
        });
        None
    }
}

/// Whether a converted Range ends past the elements of the Sequence it
/// references. A Range whose Sequence, elements, or end is missing or
/// unparseable is not judged to exceed it.
fn range_exceeds_sequence(
    record: Option<&HashMap<String, Term>>,
    properties: &HashMap<String, HashMap<String, Term>>,
) -> bool {
    let Some(record) = record else {
        return false;
    };
    let Some(sequence) = record.get(v3::SBOL_HAS_SEQUENCE).and_then(Term::as_iri) else {
        return false;
    };
    let Some(elements) = properties
        .get(sequence.as_str())
        .and_then(|sequence| sequence.get(v3::SBOL_ELEMENTS))
        .and_then(Term::as_literal)
    else {
        return false;
    };
    let Some(end) = record
        .get(v3::SBOL_END)
        .and_then(Term::as_literal)
        .and_then(|end| end.value().trim().parse::<i64>().ok())
    else {
        return false;
    };
    end > elements.value().chars().count() as i64
}
