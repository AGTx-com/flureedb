//! Finite-state representation of a repeated property-path unit.
//!
//! Epsilon transitions retain nested repetitions without expanding them to a
//! bounded number of joins. Execution visits (node, state) pairs, so cycles in
//! either the graph or the expression terminate.

use super::path::{PathModifier, PathStep};
use fluree_db_core::Sid;

#[derive(Debug, Clone)]
pub enum PathExpression {
    Predicate(Sid),
    Inverse(Box<Self>),
    Sequence(Vec<Self>),
    Alternative(Vec<Self>),
    Repeat(Box<Self>, PathModifier),
}

impl PathExpression {
    pub fn render(&self, iri: &impl Fn(&Sid) -> String) -> String {
        match self {
            Self::Predicate(p) => iri(p),
            Self::Inverse(inner) => format!("^({})", inner.render(iri)),
            Self::Sequence(parts) => format!(
                "({})",
                parts
                    .iter()
                    .map(|p| p.render(iri))
                    .collect::<Vec<_>>()
                    .join("/")
            ),
            Self::Alternative(parts) => format!(
                "({})",
                parts
                    .iter()
                    .map(|p| p.render(iri))
                    .collect::<Vec<_>>()
                    .join("|")
            ),
            Self::Repeat(inner, modifier) => format!(
                "({}){}",
                inner.render(iri),
                match modifier {
                    PathModifier::ZeroOrMore => "*",
                    PathModifier::OneOrMore => "+",
                    PathModifier::ZeroOrOne => "?",
                }
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PathTransition {
    pub to: usize,
    /// `None` consumes no graph edge.
    pub step: Option<PathStep>,
}

#[derive(Debug, Clone)]
pub struct PathAutomaton {
    pub forward: Vec<Vec<PathTransition>>,
    pub backward: Vec<Vec<PathTransition>>,
    pub start: usize,
    pub accept: usize,
    pub nullable: bool,
    pub expression: PathExpression,
}

impl PathAutomaton {
    pub fn compile(expression: PathExpression) -> Self {
        let mut machine = Self {
            forward: Vec::new(),
            backward: Vec::new(),
            start: 0,
            accept: 0,
            nullable: false,
            expression: expression.clone(),
        };
        let (start, accept) = machine.fragment(&expression, false);
        machine.start = start;
        machine.accept = accept;
        machine.backward = vec![Vec::new(); machine.forward.len()];
        for (from, edges) in machine.forward.iter().enumerate() {
            for edge in edges {
                let step = edge.step.as_ref().map(|s| PathStep {
                    predicates: s.predicates.clone(),
                    inverse: !s.inverse,
                });
                machine.backward[edge.to].push(PathTransition { to: from, step });
            }
        }
        let mut seen = vec![false; machine.forward.len()];
        let mut pending = vec![start];
        while let Some(state) = pending.pop() {
            if std::mem::replace(&mut seen[state], true) {
                continue;
            }
            pending.extend(
                machine.forward[state]
                    .iter()
                    .filter(|e| e.step.is_none())
                    .map(|e| e.to),
            );
        }
        machine.nullable = seen[accept];
        machine
    }

    pub fn predicates(&self) -> Vec<Sid> {
        let mut out = Vec::new();
        for edge in self.forward.iter().flatten() {
            if let Some(step) = &edge.step {
                for p in &step.predicates {
                    if !out.contains(p) {
                        out.push(p.clone());
                    }
                }
            }
        }
        out
    }

    fn state(&mut self) -> usize {
        let n = self.forward.len();
        self.forward.push(Vec::new());
        n
    }

    fn epsilon(&mut self, from: usize, to: usize) {
        self.forward[from].push(PathTransition { to, step: None });
    }

    fn fragment(&mut self, expr: &PathExpression, inverse: bool) -> (usize, usize) {
        if let PathExpression::Inverse(inner) = expr {
            return self.fragment(inner, !inverse);
        }
        let (start, end) = (self.state(), self.state());
        match expr {
            PathExpression::Predicate(p) => self.forward[start].push(PathTransition {
                to: end,
                step: Some(PathStep {
                    predicates: vec![p.clone()],
                    inverse,
                }),
            }),
            PathExpression::Sequence(parts) => {
                let mut tail = start;
                for i in 0..parts.len() {
                    let part = &parts[if inverse { parts.len() - 1 - i } else { i }];
                    let (a, b) = self.fragment(part, inverse);
                    self.epsilon(tail, a);
                    tail = b;
                }
                self.epsilon(tail, end);
            }
            PathExpression::Alternative(parts) => {
                for part in parts {
                    let (a, b) = self.fragment(part, inverse);
                    self.epsilon(start, a);
                    self.epsilon(b, end);
                }
            }
            PathExpression::Repeat(inner, modifier) => {
                let (a, b) = self.fragment(inner, inverse);
                self.epsilon(start, a);
                self.epsilon(b, end);
                if *modifier != PathModifier::OneOrMore {
                    self.epsilon(start, end);
                }
                if *modifier != PathModifier::ZeroOrOne {
                    self.epsilon(b, a);
                }
            }
            PathExpression::Inverse(_) => unreachable!(),
        }
        (start, end)
    }
}
