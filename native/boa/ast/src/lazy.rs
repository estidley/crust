//! Functions that are left out of a script until they are first called.
//!
//! Most functions of a large script never run. An engine that compiles them when they are first
//! called only needs to know their scopes and where their text is, so whoever reads the script can
//! already take out the rest. Then nobody has to walk through it again, or to drop it.

use std::ops::ControlFlow;

use boa_interner::Interner;

use crate::{
    Expression, Script,
    expression::{
        Call, NewTarget, SuperCall,
        access::{PropertyAccess, PropertyAccessField, SuperPropertyAccess},
        literal::ObjectMethodDefinition,
    },
    function::{
        ArrowFunction, AsyncArrowFunction, AsyncFunctionDeclaration, AsyncFunctionExpression,
        AsyncGeneratorDeclaration, AsyncGeneratorExpression, ClassDeclaration, ClassElement,
        ClassElementName, ClassExpression, FormalParameterList, FunctionBody, FunctionDeclaration,
        FunctionExpression, GeneratorDeclaration, GeneratorExpression,
    },
    operations::{ContainsSymbol, contains},
    statement::With,
    visitor::{VisitWith, Visitor, VisitorMut},
};

/// Whether a function can be read on its own again. `super` and `new.target` refer to the
/// functions around it, except that a method has a `super` of its own. Private names are only
/// checked against the classes around them when the whole script is read, and are compiled by
/// their name, so they don't matter.
#[must_use]
pub fn stands_alone(parameters: &FormalParameterList, body: &FunctionBody, method: bool) -> bool {
    struct Surroundings {
        method: bool,
    }

    impl<'ast> Visitor<'ast> for Surroundings {
        type BreakTy = ();

        fn visit_super_call(&mut self, _: &'ast SuperCall) -> ControlFlow<()> {
            ControlFlow::Break(())
        }
        fn visit_super_property_access(&mut self, _: &'ast SuperPropertyAccess) -> ControlFlow<()> {
            if self.method {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        }
        fn visit_new_target(&mut self, _: &'ast NewTarget) -> ControlFlow<()> {
            ControlFlow::Break(())
        }
    }

    let mut surroundings = Surroundings { method };
    parameters.visit_with(&mut surroundings).is_continue()
        && body.visit_with(&mut surroundings).is_continue()
}

/// Whether what is called is a function made on the spot, like in `(function () {})()`,
/// `(() => {})()` or `(function () {}).call(this)`.
#[must_use]
pub fn is_function_called_now(called: &Expression, interner: &Interner) -> bool {
    match called {
        Expression::FunctionExpression(_)
        | Expression::ArrowFunction(_)
        | Expression::AsyncFunctionExpression(_)
        | Expression::AsyncArrowFunction(_) => true,
        Expression::PropertyAccess(PropertyAccess::Simple(access)) => {
            let runs = match access.field() {
                PropertyAccessField::Const(name) => {
                    let name = interner.resolve_expect(name.sym()).utf8();
                    matches!(name, Some("call" | "apply"))
                }
                PropertyAccessField::Expr(_) => false,
            };
            let target = access.target().flatten();
            runs && matches!(
                target,
                Expression::FunctionExpression(_) | Expression::ArrowFunction(_)
            )
        }
        _ => false,
    }
}

impl Script {
    /// Takes the statements out of all functions that can be compiled when they are first called.
    /// The scopes have to be analyzed before.
    pub fn leave_functions_out(&mut self, interner: &Interner) {
        // A direct `eval` changes how the functions around it are analyzed.
        if contains(self.statements(), ContainsSymbol::DirectEval) {
            return;
        }
        let mut leaving = Leaving {
            interner,
            called_now: false,
        };
        let _ = self.visit_with_mut(&mut leaving);
    }
}

struct Leaving<'interner> {
    interner: &'interner Interner,
    /// Whether the next function is called right away, so that waiting would only mean reading it
    /// twice.
    called_now: bool,
}

impl Leaving<'_> {
    fn function(
        &mut self,
        parameters: &FormalParameterList,
        body: &mut FunctionBody,
        contains_direct_eval: bool,
    ) {
        let called_now = std::mem::take(&mut self.called_now);
        if !called_now && !contains_direct_eval && stands_alone(parameters, body, false) {
            body.leave_out();
        }
    }
}

macro_rules! functions {
    ($($visit:ident: $kind:ty),* $(,)?) => {
        $(
            fn $visit(&mut self, node: &'ast mut $kind) -> ControlFlow<()> {
                self.function(&node.parameters, &mut node.body, node.contains_direct_eval);
                node.visit_with_mut(self)
            }
        )*
    };
}

impl<'ast> VisitorMut<'ast> for Leaving<'_> {
    type BreakTy = ();

    functions! {
        visit_function_declaration_mut: FunctionDeclaration,
        visit_generator_declaration_mut: GeneratorDeclaration,
        visit_async_function_declaration_mut: AsyncFunctionDeclaration,
        visit_async_generator_declaration_mut: AsyncGeneratorDeclaration,
        visit_generator_expression_mut: GeneratorExpression,
        visit_async_function_expression_mut: AsyncFunctionExpression,
        visit_async_generator_expression_mut: AsyncGeneratorExpression,
        visit_arrow_function_mut: ArrowFunction,
        visit_async_arrow_function_mut: AsyncArrowFunction,
    }

    fn visit_function_expression_mut(
        &mut self,
        node: &'ast mut FunctionExpression,
    ) -> ControlFlow<()> {
        if node.linear_span().is_some() {
            self.function(&node.parameters, &mut node.body, node.contains_direct_eval);
        }
        node.visit_with_mut(self)
    }

    fn visit_object_method_definition_mut(
        &mut self,
        node: &'ast mut ObjectMethodDefinition,
    ) -> ControlFlow<()> {
        if !node.contains_direct_eval && stands_alone(&node.parameters, &node.body, true) {
            node.body.leave_out();
        }
        node.visit_with_mut(self)
    }

    fn visit_class_element_mut(&mut self, node: &'ast mut ClassElement) -> ControlFlow<()> {
        // A private method can't be read on its own.
        if let ClassElement::MethodDefinition(method) = node
            && let ClassElementName::PropertyName(_) = method.name()
            && !method.contains_direct_eval
            && stands_alone(&method.parameters, &method.body, true)
        {
            method.body.leave_out();
        }
        node.visit_with_mut(self)
    }

    fn visit_class_declaration_mut(
        &mut self,
        node: &'ast mut ClassDeclaration,
    ) -> ControlFlow<()> {
        self.class(&mut node.super_ref, &mut node.constructor, &mut node.elements)
    }

    fn visit_class_expression_mut(&mut self, node: &'ast mut ClassExpression) -> ControlFlow<()> {
        self.class(&mut node.super_ref, &mut node.constructor, &mut node.elements)
    }

    fn visit_call_mut(&mut self, node: &'ast mut Call) -> ControlFlow<()> {
        self.called_now = is_function_called_now(node.function().flatten(), self.interner);
        node.visit_with_mut(self)
    }

    fn visit_with_mut(&mut self, node: &'ast mut With) -> ControlFlow<()> {
        // Functions inside aren't left for later.
        self.visit_expression_mut(&mut node.expression)
    }
}

impl Leaving<'_> {
    fn class(
        &mut self,
        super_ref: &mut Option<Expression>,
        constructor: &mut Option<FunctionExpression>,
        elements: &mut [ClassElement],
    ) -> ControlFlow<()> {
        if let Some(super_ref) = super_ref {
            self.visit_expression_mut(super_ref)?;
        }
        // The constructor is compiled with its class, but the functions in it can wait.
        if let Some(constructor) = constructor {
            constructor.visit_with_mut(self)?;
        }
        for element in elements {
            self.visit_class_element_mut(element)?;
        }
        ControlFlow::Continue(())
    }
}
