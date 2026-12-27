//! Source-qualified `And`, `Or`, and `Not` `boolexpr` combinators and their
//! short-circuiting continuation evaluator (`Warcraft III.exe` 1.29.2.9231
//! `0x489eb0`/`0x4e4350`, `0x4a3ae0`/`0x4e39c0`, `0x4a39e0`/`0x4e3ad0`).
//!
//! Operands are snapshotted as immutable `Arc<BoolExpr>` trees at construction
//! time so subsequent destruction of an operand handle cannot dangle a tree.
//! Native null semantics are preserved exactly:
//! - `And(null, b)` yields `false` without evaluating `b` (`0x4e4358`).
//! - `And(a, b)` short-circuits `false` without evaluating `b` (`0x4e4361`).
//! - `Or(null, b)` evaluates `b` (or `false` if `b` is null) (`0x4e39c8`).
//! - `Or(a, b)` short-circuits `true` without evaluating `b` (`0x4e39d1`).
//! - `Not(null)` yields `false` (`0x4e3ad5`), not `true`.
use super::super::{Entry, Error, Failure, below};
use super::{NativeCallback, ObjectHost};
use pcx_script::{HandleId, Host, ScriptCall, Value, value::FunctionId};
use std::sync::Arc;

pub(super) const AND: &str = "And";
pub(super) const OR: &str = "Or";
pub(super) const NOT: &str = "Not";
const MAX_BOOLEXPR_DEPTH: u16 = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::playercolor_host) enum BoolExpr {
    Leaf(FunctionId),
    And(Option<Arc<BoolExpr>>, Option<Arc<BoolExpr>>),
    Or(Option<Arc<BoolExpr>>, Option<Arc<BoolExpr>>),
    Not(Option<Arc<BoolExpr>>),
}

impl BoolExpr {
    pub(super) fn leaf(function: FunctionId) -> Arc<Self> {
        Arc::new(Self::Leaf(function))
    }
}

pub(super) enum BoolExprStart {
    Call(FunctionId),
    Immediate(bool),
}

enum BoolExprOp {
    And { right: Option<Arc<BoolExpr>> },
    Or { right: Option<Arc<BoolExpr>> },
    Not,
}

pub(super) struct BoolExprFrame {
    native: &'static str,
    stack: Vec<BoolExprOp>,
}

/// Drive `stack` from either an unstarted subtree (`pending = Some(node)`) or
/// an already-computed boolean result (`pending = None`, `initial = result`).
fn drive_boolexpr(
    stack: &mut Vec<BoolExprOp>,
    mut current: Option<Arc<BoolExpr>>,
    mut pending_result: Option<bool>,
) -> Result<BoolExprStart, Failure> {
    loop {
        if let Some(mut result) = pending_result.take() {
            let mut next = None;
            while let Some(op) = stack.pop() {
                match op {
                    BoolExprOp::Not => result = !result,
                    BoolExprOp::And { right } => {
                        if result {
                            next = Some(right);
                            break;
                        }
                    }
                    BoolExprOp::Or { right } => {
                        if !result {
                            next = Some(right);
                            break;
                        }
                    }
                }
            }
            match next {
                Some(branch) => current = branch,
                None => return Ok(BoolExprStart::Immediate(result)),
            }
        }
        match current.take() {
            None => pending_result = Some(false),
            Some(node) => match node.as_ref() {
                BoolExpr::Leaf(function) => return Ok(BoolExprStart::Call(*function)),
                // Native `0x4e4358`: null left operand yields false without evaluating right.
                BoolExpr::And(None, _) => pending_result = Some(false),
                BoolExpr::And(Some(left), right) => {
                    stack.try_reserve(1).map_err(|_| Failure::Capacity)?;
                    stack.push(BoolExprOp::And {
                        right: right.clone(),
                    });
                    current = Some(Arc::clone(left));
                }
                // Native `0x4e39c8`: null left operand skips straight to right.
                BoolExpr::Or(None, right) => current = right.clone(),
                BoolExpr::Or(Some(left), right) => {
                    stack.try_reserve(1).map_err(|_| Failure::Capacity)?;
                    stack.push(BoolExprOp::Or {
                        right: right.clone(),
                    });
                    current = Some(Arc::clone(left));
                }
                // Native `0x4e3ad5`: Not(null) returns false, not true.
                BoolExpr::Not(None) => pending_result = Some(false),
                BoolExpr::Not(Some(inner)) => {
                    stack.try_reserve(1).map_err(|_| Failure::Capacity)?;
                    stack.push(BoolExprOp::Not);
                    current = Some(Arc::clone(inner));
                }
            },
        }
    }
}

impl ObjectHost {
    /// Resolve any live `boolexpr` handle (`Condition`, `Filter`, `And`, `Or`, `Not`).
    pub(super) fn resolve_boolexpr(
        &self,
        id: HandleId,
        name: &str,
    ) -> Result<Arc<BoolExpr>, Error> {
        match self
            .inner
            .entry(id)
            .map_err(|e| self.inner.error(name, e.failure))?
        {
            Entry::Condition { .. } => self
                .condition_callback(id)
                .map(|cb| BoolExpr::leaf(cb.function)),
            Entry::Filter { .. } => self
                .filter_callback(id)
                .map(|cb| BoolExpr::leaf(cb.function)),
            Entry::BoolExpr { expr, .. } => Ok(Arc::clone(expr)),
            Entry::DeadBoolExpr => Err(self.inner.error(name, Failure::Identity)),
            _ => Err(self.inner.error(name, Failure::WrongFamily)),
        }
    }

    fn resolve_boolexpr_with_depth(
        &self,
        value: &Value,
        name: &'static str,
    ) -> Result<Option<(Arc<BoolExpr>, u16)>, Error> {
        match value {
            Value::Null => Ok(None),
            Value::Handle(id) => match self
                .inner
                .entry(*id)
                .map_err(|e| self.inner.error(name, e.failure))?
            {
                Entry::Condition { .. } => self
                    .condition_callback(*id)
                    .map(|cb| Some((BoolExpr::leaf(cb.function), 1))),
                Entry::Filter { .. } => self
                    .filter_callback(*id)
                    .map(|cb| Some((BoolExpr::leaf(cb.function), 1))),
                Entry::BoolExpr { expr, depth } => Ok(Some((Arc::clone(expr), *depth))),
                Entry::DeadBoolExpr => Err(self.inner.error(name, Failure::Identity)),
                _ => Err(self.inner.error(name, Failure::WrongFamily)),
            },
            _ => Err(self.inner.error(name, Failure::Arguments)),
        }
    }

    /// Start evaluating `expr`. If it needs a JASS callback and has pending
    /// combinator frames, pushes `NativeCallback::BoolExpr` on top of
    /// `self.callbacks` so that finishing the expression pops itself and
    /// forwards the final `Value::Bool` to the caller frame underneath.
    pub(super) fn start_boolexpr(
        &mut self,
        expr: &Arc<BoolExpr>,
        name: &'static str,
    ) -> Result<BoolExprStart, Error> {
        // Fast path: bare leaf callback needs no wrapper frame.
        if let BoolExpr::Leaf(function) = expr.as_ref() {
            return Ok(BoolExprStart::Call(*function));
        }
        let mut stack = Vec::new();
        let outcome = drive_boolexpr(&mut stack, Some(Arc::clone(expr)), None)
            .map_err(|failure| self.inner.error(name, failure))?;
        if let BoolExprStart::Call(_) = outcome
            && !stack.is_empty()
        {
            if self.callbacks.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
                return Err(self
                    .inner
                    .error(name, Failure::Budget("nested native callbacks")));
            }
            self.callbacks
                .try_reserve(1)
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            self.callbacks.push(NativeCallback::BoolExpr(BoolExprFrame {
                native: name,
                stack,
            }));
        }
        Ok(outcome)
    }

    pub(super) fn continue_boolexpr(&mut self, value: Value) -> Result<ScriptCall, Error> {
        let name = match self.callbacks.last() {
            Some(NativeCallback::BoolExpr(frame)) => frame.native,
            _ => {
                return Err(self
                    .inner
                    .error(AND, Failure::ConditionState("no active boolexpr frame")));
            }
        };
        let Value::Bool(accepted) = value else {
            return Err(self.inner.error(
                name,
                Failure::ConditionState("predicate did not return boolean"),
            ));
        };
        let outcome = {
            let Some(NativeCallback::BoolExpr(frame)) = self.callbacks.last_mut() else {
                unreachable!("active boolexpr frame");
            };
            drive_boolexpr(&mut frame.stack, None, Some(accepted))
                .map_err(|failure| self.inner.error(name, failure))?
        };
        match outcome {
            BoolExprStart::Call(function) => Ok(ScriptCall::Call(function)),
            BoolExprStart::Immediate(result) => {
                self.callbacks.pop();
                self.continue_script_call(Value::Bool(result))
                    .map_err(|message| {
                        self.inner.error(
                            name,
                            Failure::ConditionState(if message.is_empty() {
                                "boolexpr continuation failed"
                            } else {
                                "parent continuation refused boolexpr result"
                            }),
                        )
                    })
            }
        }
    }

    pub(super) fn boolexpr_combinator_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if self.conditions.is_none() && self.filters.is_none() {
            return None;
        }
        let static_name = match name {
            AND => AND,
            OR => OR,
            NOT => NOT,
            _ => return None,
        };
        self.inner.program.natives().get(static_name)?;
        Some(self.create_boolexpr_combinator(static_name, args))
    }

    fn verify_boolexpr_combinator_contract(&self, name: &'static str) -> Result<(), Error> {
        let params: &[&str] = if name == NOT {
            &["boolexpr"]
        } else {
            &["boolexpr", "boolexpr"]
        };
        Self::contract(
            &self.inner,
            name,
            params,
            "boolexpr",
            false,
            Some("boolexpr"),
        )?;
        let native = self
            .inner
            .program
            .natives()
            .get(name)
            .ok_or_else(|| self.inner.error(name, Failure::Signature))?;
        let timer = self
            .inner
            .program
            .natives()
            .get("CreateTimer")
            .ok_or_else(|| self.inner.error(name, Failure::Signature))?;
        if native.source != timer.source {
            return Err(self.inner.error(name, Failure::Source));
        }
        if !below(&self.inner.program, "boolexpr", "handle") {
            return Err(self.inner.error(name, Failure::Signature));
        }
        Ok(())
    }

    fn create_boolexpr_combinator(
        &mut self,
        name: &'static str,
        args: &[Value],
    ) -> Result<Value, Error> {
        self.verify_boolexpr_combinator_contract(name)?;
        let (expr, depth) = match (name, args) {
            (NOT, [operand]) => {
                let inner = self.resolve_boolexpr_with_depth(operand, name)?;
                let depth = inner.as_ref().map_or(0, |(_, d)| *d).saturating_add(1);
                (BoolExpr::Not(inner.map(|(e, _)| e)), depth)
            }
            (AND | OR, [left, right]) => {
                let left = self.resolve_boolexpr_with_depth(left, name)?;
                let right = self.resolve_boolexpr_with_depth(right, name)?;
                let depth = left
                    .as_ref()
                    .map_or(0, |(_, d)| *d)
                    .max(right.as_ref().map_or(0, |(_, d)| *d))
                    .saturating_add(1);
                let expr = if name == AND {
                    BoolExpr::And(left.map(|(e, _)| e), right.map(|(e, _)| e))
                } else {
                    BoolExpr::Or(left.map(|(e, _)| e), right.map(|(e, _)| e))
                };
                (expr, depth)
            }
            _ => return Err(self.inner.error(name, Failure::Arguments)),
        };
        if depth > MAX_BOOLEXPR_DEPTH {
            return Err(self.inner.error(name, Failure::Budget("boolexpr depth")));
        }
        let id = self.inner.allocate(
            Entry::BoolExpr {
                expr: Arc::new(expr),
                depth,
            },
            name,
        )?;
        Ok(Value::Handle(id))
    }
}
