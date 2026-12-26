//! Source-qualified `Filter` wrappers in the existing session arena.
//! Wrapping retains a loaded callback and does not evaluate a predicate.
use super::super::{Entry, Error, Failure, below};
use super::ObjectHost;
use pcx_script::resolve::{Function, Program};
use pcx_script::span::Span;
use pcx_script::value::FunctionId;
use pcx_script::{HandleId, Value};

const NATIVE: &str = "Filter";
/// Caller bound on retained filter wrappers, independent of shared arena capacity.
#[derive(Clone, Copy, Debug)]
pub struct FilterBudget {
    pub max_records: usize,
}
/// Borrowed declaration in the Host's immutable Program; no callback body is copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilterCallback<'a> {
    pub function: FunctionId,
    pub name: &'a str,
    pub source: &'a str,
    pub span: Span,
}
pub(super) struct Admission {
    max_records: usize,
    retained: usize,
    destroy_null: bool,
    destroy_filter: bool,
}
impl ObjectHost {
    /// Admit the loaded `code -> filterfunc` interface and its authored ancestry.
    ///
    /// The native and each inherited type declaration share the source of the
    /// already-admitted `CreateTimer`. Parent edges are read from the Program.
    /// Only loaded functions taking nothing and returning scalar boolean are
    /// supported; exceptional native inputs are not established by these checks.
    /// Wrappers live until Host/session drop. Predicate contexts, boolean operators
    /// and destruction remain unsupported. Deferred calls need a current session
    /// callback ticket, not a bare function id rebound after replacement.
    pub fn with_filters(mut self, budget: FilterBudget) -> Result<Self, Error> {
        let fail = |reason| self.inner.error(NATIVE, reason);
        if self.filters.is_some() {
            return Err(fail(Failure::FilterState("already admitted")));
        }
        std::alloc::Layout::array::<FunctionId>(budget.max_records)
            .map_err(|_| fail(Failure::Capacity))?;
        Self::contract(
            &self.inner,
            NATIVE,
            &["code"],
            "filterfunc",
            false,
            Some("filterfunc"),
        )?;
        let native = self
            .inner
            .program
            .natives()
            .get(NATIVE)
            .ok_or_else(|| fail(Failure::Signature))?;
        let timer = self
            .inner
            .program
            .natives()
            .get("CreateTimer")
            .ok_or_else(|| fail(Failure::Signature))?;
        if native.source != timer.source {
            return Err(fail(Failure::Source));
        }
        let mut kind = native.ret.kind.name();
        if !below(&self.inner.program, kind, "boolexpr") {
            return Err(fail(Failure::Signature));
        }
        for _ in 0..=self.inner.program.types().count() {
            if kind == "handle" {
                break;
            }
            let ty = self
                .inner
                .program
                .types()
                .find(|ty| ty.name == kind)
                .ok_or_else(|| fail(Failure::Signature))?;
            if ty.source != native.source {
                return Err(fail(Failure::Source));
            }
            kind = &ty.parent;
        }
        if kind != "handle" {
            return Err(fail(Failure::Signature));
        }
        let destroy_null = if self
            .inner
            .program
            .natives()
            .get("DestroyBoolExpr")
            .is_some()
        {
            Self::contract(
                &self.inner,
                "DestroyBoolExpr",
                &["boolexpr"],
                "nothing",
                false,
                Some("boolexpr"),
            )?;
            if self
                .inner
                .program
                .natives()
                .get("DestroyBoolExpr")
                .expect("checked declaration")
                .source
                != native.source
            {
                return Err(self.inner.error("DestroyBoolExpr", Failure::Source));
            }
            true
        } else {
            false
        };
        let destroy_filter = if self.inner.program.natives().get("DestroyFilter").is_some() {
            Self::contract(
                &self.inner,
                "DestroyFilter",
                &["filterfunc"],
                "nothing",
                false,
                Some("filterfunc"),
            )?;
            if self
                .inner
                .program
                .natives()
                .get("DestroyFilter")
                .expect("checked declaration")
                .source
                != native.source
            {
                return Err(self.inner.error("DestroyFilter", Failure::Source));
            }
            true
        } else {
            false
        };
        self.filters = Some(Admission {
            max_records: budget.max_records,
            retained: 0,
            destroy_null,
            destroy_filter,
        });
        Ok(self)
    }
    /// Inspect a real wrapper; an ordinary reserved identity of the same type refuses.
    pub fn filter_callback(&self, id: HandleId) -> Result<FilterCallback<'_>, Error> {
        if self.filters.is_none() {
            return Err(self
                .inner
                .error(NATIVE, Failure::FilterState("not admitted")));
        }
        let function = match self
            .inner
            .entry(id)
            .map_err(|e| self.inner.error(NATIVE, e.failure))?
        {
            Entry::Filter { function } => *function,
            Entry::DeadBoolExpr => return Err(self.inner.error(NATIVE, Failure::Identity)),
            _ => return Err(self.inner.error(NATIVE, Failure::WrongFamily)),
        };
        let declared = callback(&self.inner.program, function)
            .map_err(|reason| self.inner.error(NATIVE, reason))?;
        Ok(FilterCallback {
            function,
            name: &declared.name,
            source: &declared.source,
            span: declared.span,
        })
    }
    pub(super) fn filter_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let admitted = self.filters.as_ref()?;
        if name == "DestroyBoolExpr" && admitted.destroy_null {
            return Some(self.destroy_boolexpr(args));
        }
        if name == "DestroyFilter" && admitted.destroy_filter {
            return Some(self.destroy_filter(args));
        }
        if name != NATIVE {
            return None;
        }
        Some(self.create_filter(args))
    }
    fn create_filter(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [Value::Code(function)] = args else {
            return Err(self.inner.error(
                NATIVE,
                Failure::FilterState("expected one loaded code callback"),
            ));
        };
        callback(&self.inner.program, *function)
            .map_err(|reason| self.inner.error(NATIVE, reason))?;
        let admitted = self.filters.as_mut().ok_or_else(|| {
            self.inner
                .error(NATIVE, Failure::FilterState("not admitted"))
        })?;
        if admitted.retained >= admitted.max_records {
            return Err(self.inner.error(NATIVE, Failure::Budget("filter wrappers")));
        }
        // Recreation choice: one distinct wrapper token per successful `Filter`
        // call, even for repeated `code` values. Native repeated-code identity
        // (intern vs distinct) remains unqualified; see TRACKER filter-wrappers
        // frontier and `docs/re-notes/script-filter-wrappers.md`. Revisit only
        // with a native repeated-code trace; do not intern by assumption.
        let id = self.inner.allocate(
            Entry::Filter {
                function: *function,
            },
            NATIVE,
        )?;
        admitted.retained += 1;
        Ok(Value::Handle(id))
    }
}
fn callback(program: &Program, id: FunctionId) -> Result<&Function, Failure> {
    let function = program
        .functions()
        .get(id.index())
        .ok_or(Failure::FilterState("callback is not a loaded function"))?;
    if !function.params.is_empty() || function.ret.array || function.ret.kind.name() != "boolean" {
        return Err(Failure::FilterState(
            "callback takes nothing returns boolean",
        ));
    }
    Ok(function)
}
