//! Policy-layer validation of mined abstractions (checklist §9.3).
//!
//! `mine.rs` intentionally sees only a corpus-shaped `&[Node]`: that keeps its
//! greedy MDL objective independent of task identities.  The filters here need
//! those identities, because three occurrences in one solution are not evidence
//! of reuse across tasks.  Policies therefore pass only already-solved,
//! base-expanded representatives to [`CandidateFilter`].  A later policy cannot
//! make a candidate appear in an earlier task, and all policies draw their one
//! [`CandidateFilterConfig`] from the shared experiment configuration (rule 6).
//!
//! This module reports accepted definitions rather than assembling a filtered
//! `SearchLibrary`.  Removing a prerequisite can leave a later abstraction
//! dangling; dependency closure and revalidation are deliberately the next
//! checklist step (§9.5), not a hidden side effect of filtering.

use std::collections::{BTreeMap, BTreeSet};

use crate::abstraction::{AbstractionLibrary, SearchLibrary};
use crate::ast::{
    Abstraction, Library, Node, count_operator_nodes, expand, learned_operator, normalize,
    operator_truth_table, substitute, validate_node,
};
use crate::errors::{AstError, CandidateFilterError, SchemaError};
use crate::mine::{MinedAbstraction, MiningResult, Utility, rescore_and_rewrite};
use crate::operators::{PRIMITIVE_OPERATORS, compute_concept_id};
use crate::schemas::CandidateFilterConfig;

/// A solved task's representative after all abstractions active at solution time
/// have been expanded into the base DSL.
///
/// `task_index` is the attempted-task position, not a regime label or hidden
/// generator identifier.  It is enough to distinguish task solutions while
/// keeping the filter unable to inspect forbidden information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSolutionProvenance {
    pub task_index: usize,
    pub expanded_solution: Node,
}

impl TaskSolutionProvenance {
    /// Expand a representative while its backing library is still available.
    pub fn from_representative(
        task_index: usize,
        representative: &Node,
        library: &Library,
    ) -> Result<Self, AstError> {
        Self::from_expanded(task_index, expand(representative, library)?)
    }

    /// Record a solution that is already in the base DSL.
    pub fn from_expanded(task_index: usize, expanded_solution: Node) -> Result<Self, AstError> {
        validate_node(&expanded_solution, &Library::new(), None)?;
        Ok(Self {
            task_index,
            expanded_solution,
        })
    }
}

/// The reason a mined candidate failed one of the policy-level §9.3 checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateRejection {
    TooFewDistinctTaskSolutions { observed: u32, required: u32 },
    TooFewDistinctBelowRootSolutions { observed: u32, required: u32 },
    ExpandedBodyTooSmall { observed: u32, required: u32 },
    ExpandedBodyTooLarge { observed: u32, maximum: u32 },
}

/// Evidence collected for one candidate, retained for reporting and audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateEvidence {
    pub distinct_task_solutions: u32,
    pub distinct_below_root_solutions: u32,
    pub expanded_operator_nodes: u32,
}

/// A candidate accepted by all policy-level checks.
#[derive(Debug, Clone, PartialEq)]
pub struct AcceptedCandidate {
    pub candidate: MinedAbstraction,
    pub evidence: CandidateEvidence,
}

/// A candidate and every check it failed (rather than only the first failure).
#[derive(Debug, Clone, PartialEq)]
pub struct RejectedCandidate {
    pub candidate: MinedAbstraction,
    pub evidence: CandidateEvidence,
    pub reasons: Vec<CandidateRejection>,
}

/// The complete, reportable outcome of applying one shared filter.
#[derive(Debug, Clone, PartialEq)]
pub struct CandidateFilterReport {
    /// Copied into the report so checkpoint artifacts disclose every threshold.
    pub config: CandidateFilterConfig,
    pub accepted: Vec<AcceptedCandidate>,
    pub rejected: Vec<RejectedCandidate>,
}

/// Applies the task-aware portion of the §9.3 candidate filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateFilter {
    config: CandidateFilterConfig,
}

impl CandidateFilter {
    /// Construct a filter from the run-wide, validated thresholds.
    pub fn new(config: CandidateFilterConfig) -> Result<Self, SchemaError> {
        config.validate()?;
        Ok(Self { config })
    }

    /// The thresholds this filter will report and apply.
    pub fn config(&self) -> CandidateFilterConfig {
        self.config
    }

    /// Filter one mining result using only historical solved-task provenance.
    ///
    /// Candidate bodies and solutions are matched after recursive expansion.
    /// This makes a nested candidate visible in the base-expanded task syntax
    /// that existed before the miner introduced its intermediate calls.
    pub fn filter(
        &self,
        mining: &MiningResult,
        provenance: &[TaskSolutionProvenance],
    ) -> Result<CandidateFilterReport, CandidateFilterError> {
        validate_provenance(provenance)?;

        let mut accepted = Vec::new();
        let mut rejected = Vec::new();
        for candidate in &mining.abstractions {
            let (evidence, reasons) = self.assess(candidate, &mining.library, provenance)?;
            if reasons.is_empty() {
                accepted.push(AcceptedCandidate {
                    candidate: candidate.clone(),
                    evidence,
                });
            } else {
                rejected.push(RejectedCandidate {
                    candidate: candidate.clone(),
                    evidence,
                    reasons,
                });
            }
        }

        Ok(CandidateFilterReport {
            config: self.config,
            accepted,
            rejected,
        })
    }

    fn assess(
        &self,
        candidate: &MinedAbstraction,
        library: &Library,
        provenance: &[TaskSolutionProvenance],
    ) -> Result<(CandidateEvidence, Vec<CandidateRejection>), CandidateFilterError> {
        let body = expand(&candidate.abstraction.body, library)?;
        let evidence = evidence_for(&body, provenance);
        Ok((evidence, self.rejections(evidence)))
    }

    fn rejections(&self, evidence: CandidateEvidence) -> Vec<CandidateRejection> {
        let mut reasons = Vec::new();
        if evidence.distinct_task_solutions < self.config.min_distinct_task_solutions {
            reasons.push(CandidateRejection::TooFewDistinctTaskSolutions {
                observed: evidence.distinct_task_solutions,
                required: self.config.min_distinct_task_solutions,
            });
        }
        if evidence.distinct_below_root_solutions < self.config.min_distinct_below_root_solutions {
            reasons.push(CandidateRejection::TooFewDistinctBelowRootSolutions {
                observed: evidence.distinct_below_root_solutions,
                required: self.config.min_distinct_below_root_solutions,
            });
        }
        if evidence.expanded_operator_nodes < self.config.min_expanded_operator_nodes {
            reasons.push(CandidateRejection::ExpandedBodyTooSmall {
                observed: evidence.expanded_operator_nodes,
                required: self.config.min_expanded_operator_nodes,
            });
        }
        if evidence.expanded_operator_nodes > self.config.max_expanded_operator_nodes {
            reasons.push(CandidateRejection::ExpandedBodyTooLarge {
                observed: evidence.expanded_operator_nodes,
                maximum: self.config.max_expanded_operator_nodes,
            });
        }
        reasons
    }
}

/// Why a candidate accepted by §9.3 did not survive dependency closure.
#[derive(Debug, Clone, PartialEq)]
pub enum DependencyClosureRejection {
    /// Inlining a filtered prerequisite made its exact MDL score insufficient.
    UtilityBelowMinimum {
        concept_id: String,
        utility: Utility,
        required: i64,
    },
    /// Its rewritten body no longer meets the same task-aware candidate filter.
    CandidateFilter {
        concept_id: String,
        evidence: CandidateEvidence,
        reasons: Vec<CandidateRejection>,
    },
    /// It became semantically identical to a concept already active.
    SemanticDuplicate {
        concept_id: String,
        existing_concept_id: String,
    },
}

/// A dependency-closed library rebuilt from accepted candidates.
#[derive(Debug, Clone, PartialEq)]
pub struct DependencyClosure {
    /// Revalidated candidates committed in dependency order.
    pub abstractions: Vec<MinedAbstraction>,
    /// Accepted candidates that became invalid while dependencies were repaired.
    pub rejected: Vec<DependencyClosureRejection>,
    /// Original mined concept id → active semantic concept id, including merges.
    pub concept_id_remaps: BTreeMap<String, String>,
    /// Validated active search library, ready to price.
    pub library: SearchLibrary,
}

impl CandidateFilter {
    /// Repair dependencies after applying [`CandidateFilter::filter`].
    ///
    /// The miner only ever creates references to earlier commits.  This method
    /// walks that order, inlines rejected earlier definitions, recomputes the
    /// normalized realization and semantic concept identities plus exact MDL
    /// utility, then reapplies the task-aware filters. A candidate that now fails is itself treated as
    /// removed, so later definitions inline it in turn.
    pub fn close_dependencies(
        &self,
        mining: &MiningResult,
        filtered: &CandidateFilterReport,
        provenance: &[TaskSolutionProvenance],
    ) -> Result<DependencyClosure, CandidateFilterError> {
        validate_provenance(provenance)?;
        let mined_ids: BTreeSet<String> = mining
            .abstractions
            .iter()
            .map(|candidate| candidate.concept_id().to_owned())
            .collect();
        let accepted_ids: BTreeSet<&str> = filtered
            .accepted
            .iter()
            .map(|accepted| accepted.candidate.concept_id())
            .collect();

        // `library` contains the seed plus all commits. Retain the seed: it was
        // already active before this mining run and is not a filter candidate.
        let mut definitions: AbstractionLibrary = mining
            .library
            .iter()
            .filter(|(concept_id, _)| !mined_ids.contains(*concept_id))
            .map(|(concept_id, abstraction)| (concept_id.clone(), abstraction.clone()))
            .collect();
        let mut current = mining.source_corpus.clone();
        let mut active = Vec::new();
        let mut rejected = Vec::new();
        let mut remaps = BTreeMap::new();

        for original in &mining.abstractions {
            let old_id = original.concept_id();
            if !accepted_ids.contains(old_id) {
                continue;
            }

            // `Abstraction::new` derives its realization id from the normalized
            // body. Keep this tree's original child order for the miner's
            // structural rewrite, whose matching order is intentionally frozen.
            let body = materialize_body(
                &original.abstraction.body,
                &mining.library,
                &mined_ids,
                &remaps,
            )?;
            let provisional = Abstraction::new("", original.arity(), body.clone());
            let truth_table = operator_truth_table(&provisional, &definitions)?;
            let concept_id = compute_concept_id(original.arity(), truth_table)?;

            if definitions.contains_key(&concept_id) {
                remaps.insert(old_id.to_owned(), concept_id.clone());
                rejected.push(DependencyClosureRejection::SemanticDuplicate {
                    concept_id: old_id.to_owned(),
                    existing_concept_id: concept_id,
                });
                continue;
            }

            let abstraction = Abstraction::new(concept_id.clone(), original.arity(), body);
            let (utility, num_uses, rewritten) = rescore_and_rewrite(&current, &abstraction);
            if utility.net < mining.min_utility {
                rejected.push(DependencyClosureRejection::UtilityBelowMinimum {
                    concept_id: old_id.to_owned(),
                    utility,
                    required: mining.min_utility,
                });
                continue;
            }

            let mut with_candidate = definitions.clone();
            with_candidate.insert(concept_id.clone(), abstraction.clone());
            let operator = learned_operator(&abstraction, &with_candidate)?;
            let candidate = MinedAbstraction {
                abstraction,
                operator,
                utility,
                num_uses,
                compression_ratio: ratio(&rewritten, &current),
            };
            let (evidence, reasons) = self.assess(&candidate, &with_candidate, provenance)?;
            if !reasons.is_empty() {
                rejected.push(DependencyClosureRejection::CandidateFilter {
                    concept_id: old_id.to_owned(),
                    evidence,
                    reasons,
                });
                continue;
            }

            remaps.insert(old_id.to_owned(), concept_id.clone());
            definitions = with_candidate;
            current = rewritten;
            active.push(candidate);
        }

        let mut operators = PRIMITIVE_OPERATORS.to_vec();
        for abstraction in definitions.values() {
            operators.push(learned_operator(abstraction, &definitions)?);
        }
        let library = SearchLibrary::new(operators).with_abstractions(definitions);
        library.validate()?;
        Ok(DependencyClosure {
            abstractions: active,
            rejected,
            concept_id_remaps: remaps,
            library,
        })
    }
}

/// Inline filtered mined calls while retaining active predecessors and seed calls.
fn materialize_body(
    node: &Node,
    original_library: &Library,
    mined_ids: &BTreeSet<String>,
    remaps: &BTreeMap<String, String>,
) -> Result<Node, CandidateFilterError> {
    match node {
        Node::Variable { .. } | Node::Parameter { .. } => Ok(node.clone()),
        Node::PrimitiveCall { operator, children } => Ok(Node::primitive(
            *operator,
            children
                .iter()
                .map(|child| materialize_body(child, original_library, mined_ids, remaps))
                .collect::<Result<_, _>>()?,
        )),
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let children = children
                .iter()
                .map(|child| materialize_body(child, original_library, mined_ids, remaps))
                .collect::<Result<Vec<_>, _>>()?;
            if let Some(active_id) = remaps.get(concept_id) {
                return Ok(Node::abstraction(active_id.clone(), children));
            }
            if mined_ids.contains(concept_id) {
                let removed = original_library.get(concept_id).ok_or_else(|| {
                    AstError::DanglingAbstraction {
                        concept_id: concept_id.clone(),
                    }
                })?;
                return Ok(substitute(
                    &materialize_body(&removed.body, original_library, mined_ids, remaps)?,
                    &children,
                )?);
            }
            Ok(Node::abstraction(concept_id.clone(), children))
        }
    }
}

fn ratio(after: &[Node], before: &[Node]) -> f64 {
    let before = before.iter().map(crate::ast::language_cost).sum::<u32>();
    if before == 0 {
        1.0
    } else {
        after.iter().map(crate::ast::language_cost).sum::<u32>() as f64 / before as f64
    }
}

fn validate_provenance(provenance: &[TaskSolutionProvenance]) -> Result<(), CandidateFilterError> {
    let mut task_indices = BTreeSet::new();
    for solution in provenance {
        if !task_indices.insert(solution.task_index) {
            return Err(CandidateFilterError::DuplicateTaskIndex {
                task_index: solution.task_index,
            });
        }
        validate_node(&solution.expanded_solution, &Library::new(), None).map_err(|source| {
            CandidateFilterError::InvalidTaskSolution {
                task_index: solution.task_index,
                source,
            }
        })?;
    }
    Ok(())
}

fn evidence_for(body: &Node, provenance: &[TaskSolutionProvenance]) -> CandidateEvidence {
    let body = normalize(body);
    let mut distinct_task_solutions = 0;
    let mut distinct_below_root_solutions = 0;
    for solution in provenance {
        let solution = normalize(&solution.expanded_solution);
        let at_root = matches_pattern(&body, &solution);
        let below_root = solution
            .children()
            .iter()
            .any(|child| child.iter().any(|node| matches_pattern(&body, node)));
        if at_root || below_root {
            distinct_task_solutions += 1;
        }
        if below_root {
            distinct_below_root_solutions += 1;
        }
    }
    CandidateEvidence {
        distinct_task_solutions,
        distinct_below_root_solutions,
        expanded_operator_nodes: count_operator_nodes(&body),
    }
}

/// Structural matcher for a parameterized abstraction body.
fn matches_pattern(pattern: &Node, node: &Node) -> bool {
    let arity = pattern
        .iter()
        .filter_map(|node| match node {
            Node::Parameter { index } => Some(*index),
            _ => None,
        })
        .max()
        .map_or(0, |max| max + 1);
    let mut bindings = vec![None; arity as usize];
    match_pattern(pattern, node, &mut bindings)
}

fn match_pattern(pattern: &Node, node: &Node, bindings: &mut [Option<Node>]) -> bool {
    match pattern {
        Node::Parameter { index } => match bindings.get_mut(*index as usize) {
            None => false,
            Some(slot @ None) => {
                *slot = Some(node.clone());
                true
            }
            Some(Some(bound)) => bound == node,
        },
        Node::Variable { index } => {
            matches!(node, Node::Variable { index: other } if index == other)
        }
        Node::PrimitiveCall { operator, children } => match node {
            Node::PrimitiveCall {
                operator: other,
                children: other_children,
            } if operator == other && children.len() == other_children.len() => {
                let mut forward = bindings.to_vec();
                if children
                    .iter()
                    .zip(other_children)
                    .all(|(left, right)| match_pattern(left, right, &mut forward))
                {
                    bindings.clone_from_slice(&forward);
                    return true;
                }
                if !operator.commutative() {
                    return false;
                }
                let mut reversed = bindings.to_vec();
                if children
                    .iter()
                    .zip(other_children.iter().rev())
                    .all(|(left, right)| match_pattern(left, right, &mut reversed))
                {
                    bindings.clone_from_slice(&reversed);
                    true
                } else {
                    false
                }
            }
            _ => false,
        },
        // Fully expanded candidate bodies cannot contain learned calls. Keeping
        // this branch makes malformed input fail closed rather than match by id.
        Node::AbstractionCall { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abstraction::AbstractionLibrary;
    use crate::ast::{Abstraction, learned_operator};
    use crate::mine::Utility;
    use crate::operators::PrimitiveOperator::{And, Not, Or};

    fn var(index: u32) -> Node {
        Node::variable(index)
    }

    fn param(index: u32) -> Node {
        Node::parameter(index)
    }

    fn and(left: Node, right: Node) -> Node {
        Node::primitive(And, vec![left, right])
    }

    fn not(child: Node) -> Node {
        Node::primitive(Not, vec![child])
    }

    fn or(left: Node, right: Node) -> Node {
        Node::primitive(Or, vec![left, right])
    }

    fn candidate_result(body: Node, arity: u32) -> MiningResult {
        let abstraction = Abstraction::new("candidate", arity, body);
        let mut library = AbstractionLibrary::new();
        library.insert("candidate".to_owned(), abstraction.clone());
        let operator = learned_operator(&abstraction, &library).unwrap();
        MiningResult {
            abstractions: vec![MinedAbstraction {
                abstraction,
                operator,
                utility: Utility {
                    corpus_saving: 1,
                    definition_cost: 0,
                    net: 1,
                },
                num_uses: 3,
                compression_ratio: 0.5,
            }],
            source_corpus: Vec::new(),
            min_utility: 1,
            rewritten: Vec::new(),
            library,
            original_cost: 0,
            final_cost: 0,
            compression_ratio: 1.0,
        }
    }

    fn binary_body() -> Node {
        and(param(0), not(param(1)))
    }

    fn binary_instance(left: u32, right: u32) -> Node {
        and(var(left), not(var(right)))
    }

    fn provenance(task_index: usize, program: Node) -> TaskSolutionProvenance {
        TaskSolutionProvenance::from_expanded(task_index, program).unwrap()
    }

    fn filter() -> CandidateFilter {
        CandidateFilter::new(CandidateFilterConfig::default()).unwrap()
    }

    fn nested_mining_result() -> (MiningResult, Vec<TaskSolutionProvenance>, String, String) {
        let first = Abstraction::new("first", 1, not(param(0)));
        let mut library = AbstractionLibrary::new();
        library.insert("first".to_owned(), first.clone());
        let second_body = and(Node::abstraction("first", vec![param(0)]), param(1));
        let second_id = crate::operators::compute_concept_id(
            2,
            crate::ast::operator_truth_table(
                &Abstraction::new("", 2, second_body.clone()),
                &library,
            )
            .unwrap(),
        )
        .unwrap();
        let second = Abstraction::new(second_id.clone(), 2, second_body);
        library.insert(second_id.clone(), second.clone());

        let first_mined = MinedAbstraction {
            operator: learned_operator(&first, &library).unwrap(),
            abstraction: first,
            utility: Utility {
                corpus_saving: 5,
                definition_cost: 2,
                net: 3,
            },
            num_uses: 5,
            compression_ratio: 0.5,
        };
        let second_mined = MinedAbstraction {
            operator: learned_operator(&second, &library).unwrap(),
            abstraction: second.clone(),
            // The closure must replace these stale values with an exact score.
            utility: Utility {
                corpus_saving: 99,
                definition_cost: 1,
                net: 98,
            },
            num_uses: 99,
            compression_ratio: 0.01,
        };
        let source_corpus = vec![
            or(and(not(var(0)), var(1)), var(2)),
            or(and(not(var(1)), var(2)), var(3)),
            or(and(not(var(2)), var(3)), var(0)),
            and(not(var(3)), var(0)),
            and(not(var(0)), var(2)),
        ];
        let provenance = source_corpus
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, program)| provenance(index, program))
            .collect();
        (
            MiningResult {
                abstractions: vec![first_mined, second_mined],
                source_corpus,
                min_utility: 1,
                rewritten: Vec::new(),
                library,
                original_cost: 0,
                final_cost: 0,
                compression_ratio: 1.0,
            },
            provenance,
            "first".to_owned(),
            second_id,
        )
    }

    #[test]
    fn filtering_a_dependency_inlines_rescores_and_revalidates_its_dependent() {
        let (mining, provenance, removed_id, dependent_id) = nested_mining_result();
        let candidate_filter = filter();
        let filtered = candidate_filter.filter(&mining, &provenance).unwrap();
        assert!(
            filtered
                .rejected
                .iter()
                .any(|candidate| candidate.candidate.concept_id() == removed_id)
        );
        assert_eq!(filtered.accepted.len(), 1, "{:?}", filtered.rejected);

        let closure = candidate_filter
            .close_dependencies(&mining, &filtered, &provenance)
            .unwrap();
        assert_eq!(closure.abstractions.len(), 1, "{:?}", closure.rejected);
        let rebuilt = &closure.abstractions[0];
        assert_eq!(
            closure.concept_id_remaps.get(&dependent_id),
            Some(&rebuilt.concept_id().to_owned())
        );
        assert!(
            rebuilt
                .abstraction
                .body
                .iter()
                .all(|node| !matches!(node, Node::AbstractionCall { .. }))
        );
        assert_ne!(
            rebuilt.abstraction.realization_id,
            mining.abstractions[1].abstraction.realization_id
        );
        assert_eq!(rebuilt.utility.net, 1);
        assert_eq!(rebuilt.num_uses, 5);
        assert!(!closure.library.abstractions().contains_key(&removed_id));
        closure.library.validate().unwrap();
    }

    #[test]
    fn accepts_a_reused_nontrivial_candidate() {
        let mining = candidate_result(binary_body(), 2);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(binary_instance(0, 1), var(2))),
                    provenance(1, or(binary_instance(1, 2), var(3))),
                    provenance(2, binary_instance(2, 3)),
                ],
            )
            .unwrap();

        assert_eq!(report.config, CandidateFilterConfig::default());
        assert_eq!(report.rejected.len(), 0);
        assert_eq!(report.accepted.len(), 1);
        assert_eq!(
            report.accepted[0].evidence,
            CandidateEvidence {
                distinct_task_solutions: 3,
                distinct_below_root_solutions: 2,
                expanded_operator_nodes: 2,
            }
        );
    }

    #[test]
    fn rejects_too_few_distinct_task_solutions() {
        let mining = candidate_result(binary_body(), 2);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(binary_instance(0, 1), var(2))),
                    provenance(1, or(binary_instance(1, 2), var(3))),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::TooFewDistinctTaskSolutions {
                observed: 2,
                required: 3,
            }]
        );
    }

    #[test]
    fn rejects_occurrences_that_never_appear_below_a_root() {
        let mining = candidate_result(binary_body(), 2);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, binary_instance(0, 1)),
                    provenance(1, binary_instance(1, 2)),
                    provenance(2, binary_instance(2, 3)),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::TooFewDistinctBelowRootSolutions {
                observed: 0,
                required: 2,
            }]
        );
    }

    #[test]
    fn rejects_an_expanded_body_with_too_few_operator_nodes() {
        let mining = candidate_result(not(param(0)), 1);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(not(var(0)), var(1))),
                    provenance(1, or(not(var(1)), var(2))),
                    provenance(2, not(var(2))),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::ExpandedBodyTooSmall {
                observed: 1,
                required: 2,
            }]
        );
    }

    #[test]
    fn rejects_an_expanded_body_above_the_configured_maximum() {
        let body = (0..21).fold(param(0), |node, _| not(node));
        let mining = candidate_result(body, 1);
        let instance = |index| (0..21).fold(var(index), |node, _| not(node));
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(instance(0), var(1))),
                    provenance(1, or(instance(1), var(2))),
                    provenance(2, instance(2)),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::ExpandedBodyTooLarge {
                observed: 21,
                maximum: 20,
            }]
        );
    }

    #[test]
    fn rejects_duplicate_task_provenance_instead_of_double_counting_it() {
        let mining = candidate_result(binary_body(), 2);
        let error = filter()
            .filter(
                &mining,
                &[
                    provenance(0, binary_instance(0, 1)),
                    provenance(0, binary_instance(1, 2)),
                ],
            )
            .unwrap_err();
        assert_eq!(
            error,
            CandidateFilterError::DuplicateTaskIndex { task_index: 0 }
        );
    }
}
