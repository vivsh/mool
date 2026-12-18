//! SQL expression and predicate AST nodes and their builders.
use std::marker::PhantomData;
use std::sync::Arc;

use crate::argvalue::ArgValue;
use crate::relations::ReferenceMeta;

use super::extension::{CustomExpressionSpec, FunctionSpec};
use super::handles::{ColumnOwner, Table, VarId};
use super::source::SourceColumnRef;
use super::window::WindowSpec;

/// Typed SQL expression node.
#[derive(Clone)]
pub struct Expr<T> {
    pub(super) node: ExprNode,
    _marker: PhantomData<fn() -> T>,
}

/// Boolean SQL predicate node.
#[derive(Clone)]
pub struct Predicate {
    pub(super) node: ExprNode,
}

/// SQL ordering expression.
#[derive(Clone)]
pub struct OrderExpr {
    pub(super) expr: ExprNode,
    pub(super) desc: bool,
}

#[derive(Clone)]
pub(super) enum ExprNode {
    Column(ColumnRef),
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    Excluded(ColumnRef),
    Value(ValueNode),
    Binary {
        left: Box<ExprNode>,
        op: &'static str,
        right: Box<ExprNode>,
    },
    Unary {
        op: &'static str,
        expr: Box<ExprNode>,
    },
    NullCheck {
        expr: Box<ExprNode>,
        negated: bool,
    },
    Between {
        expr: Box<ExprNode>,
        lower: Box<ExprNode>,
        upper: Box<ExprNode>,
        negated: bool,
    },
    Bool {
        left: Box<ExprNode>,
        op: &'static str,
        right: Box<ExprNode>,
    },
    Function {
        function: Arc<dyn FunctionSpec>,
        args: Vec<ExprNode>,
        args_syntax: FunctionArgSyntax,
    },
    Custom {
        expression: Arc<dyn CustomExpressionSpec>,
        args: Vec<ExprNode>,
    },
    #[cfg(feature = "text-search")]
    TextSearch {
        table: Table,
        name: Arc<str>,
        query: Box<ExprNode>,
        result: TextSearchResult,
        mode: TextQueryMode,
    },
    #[cfg(feature = "fuzzy-search")]
    Fuzzy {
        column: ColumnRef,
        query: Box<ExprNode>,
        operation: FuzzyOperation,
        threshold: Option<Box<ExprNode>>,
    },
    #[cfg(feature = "vector")]
    VectorDistance {
        column: ColumnRef,
        query: Box<ExprNode>,
        operation: VectorOperation,
    },
    Over {
        expr: Box<ExprNode>,
        window: WindowSpec,
    },
    InSource {
        left: Box<ExprNode>,
        source: SourceColumnRef,
    },
    InList {
        left: Box<ExprNode>,
        values: Vec<ExprNode>,
        negated: bool,
    },
    RelationExists {
        reference: ReferenceMeta,
        target: Table,
        predicate: Option<Box<ExprNode>>,
        negated: bool,
    },
    RelationAggregate {
        function: &'static str,
        reference: ReferenceMeta,
        target: Table,
        expr: Option<Box<ExprNode>>,
    },
    ManyToManyExists {
        from_through: ReferenceMeta,
        through_to: ReferenceMeta,
        through: Table,
        target: Table,
        predicate: Option<Box<ExprNode>>,
        negated: bool,
    },
}

/// Result shape produced by a full-text expression.
#[cfg(feature = "text-search")]
#[derive(Clone, Copy)]
pub(super) enum TextSearchResult {
    Matches,
    Relevance,
}

/// Dialect-aware parsing mode for a full-text query string.
#[cfg(feature = "text-search")]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum TextQueryMode {
    Plain,
    Phrase,
    WebSearch,
    NaturalLanguage,
    Boolean,
}

/// Exact trigram operation represented by a fuzzy expression.
#[cfg(feature = "fuzzy-search")]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum FuzzyOperation {
    Similarity,
    Distance,
    MinimumSimilarity,
    ThresholdMatch,
    WordSimilarity,
    StrictWordSimilarity,
}

/// Vector operation represented without embedding raw SQL in the AST.
#[cfg(feature = "vector")]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum VectorOperation {
    L2Distance,
    CosineDistance,
    CosineSimilarity,
    InnerProduct,
    L1Distance,
}

/// SQL syntax used for a function call's argument list.
#[derive(Clone, Copy)]
pub(super) enum FunctionArgSyntax {
    Expressions,
    Star,
}

/// Type-erased column identity for advanced dynamic column collections.
#[derive(Clone)]
pub struct ColumnRef {
    pub(super) owner: ColumnOwner,
    pub(super) name: Arc<str>,
}

#[derive(Clone)]
pub(super) enum ValueNode {
    Val {
        name: Option<String>,
        rust_type: &'static str,
        value: ArgValue,
    },
    Var {
        id: VarId,
        name: Option<Arc<str>>,
        rust_type: &'static str,
    },
}

impl<T> Expr<T> {
    pub(super) fn new(node: ExprNode) -> Self {
        Self {
            node,
            _marker: PhantomData,
        }
    }

    /// Adds two typed expressions.
    pub fn plus<R>(self, rhs: R) -> Self
    where
        R: IntoExpr<T>,
    {
        Self::new(ExprNode::Binary {
            left: Box::new(self.node),
            op: "+",
            right: Box::new(rhs.into_expr().node),
        })
    }

    /// Subtracts one typed expression from another.
    pub fn minus<R>(self, rhs: R) -> Self
    where
        R: IntoExpr<T>,
    {
        self.arithmetic("-", rhs)
    }

    /// Multiplies two typed expressions.
    pub fn times<R>(self, rhs: R) -> Self
    where
        R: IntoExpr<T>,
    {
        self.arithmetic("*", rhs)
    }

    /// Divides one typed expression by another.
    pub fn divide_by<R>(self, rhs: R) -> Self
    where
        R: IntoExpr<T>,
    {
        self.arithmetic("/", rhs)
    }

    /// Computes the remainder of two typed expressions.
    pub fn modulo<R>(self, rhs: R) -> Self
    where
        R: IntoExpr<T>,
    {
        self.arithmetic("%", rhs)
    }

    /// Equality predicate.
    pub fn eq<R>(self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("=", rhs)
    }

    /// Inequality predicate.
    pub fn ne<R>(self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("!=", rhs)
    }

    /// Less-than predicate.
    pub fn lt<R>(self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("<", rhs)
    }

    /// Less-than-or-equal predicate.
    pub fn lte<R>(self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare("<=", rhs)
    }

    /// Greater-than predicate.
    pub fn gt<R>(self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare(">", rhs)
    }

    /// Greater-than-or-equal predicate.
    pub fn gte<R>(self, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        self.compare(">=", rhs)
    }

    /// Tests whether this expression is SQL `NULL`.
    pub fn is_null(&self) -> Predicate {
        self.null_check(false)
    }

    /// Tests whether this expression is not SQL `NULL`.
    pub fn is_not_null(&self) -> Predicate {
        self.null_check(true)
    }

    /// Tests whether this expression is within an inclusive range.
    pub fn between<L, U>(self, lower: L, upper: U) -> Predicate
    where
        L: IntoExpr<T>,
        U: IntoExpr<T>,
    {
        self.range(lower, upper, false)
    }

    /// Tests whether this expression is outside an inclusive range.
    pub fn not_between<L, U>(self, lower: L, upper: U) -> Predicate
    where
        L: IntoExpr<T>,
        U: IntoExpr<T>,
    {
        self.range(lower, upper, true)
    }

    /// Ascending order expression.
    pub fn asc(self) -> OrderExpr {
        OrderExpr {
            expr: self.node,
            desc: false,
        }
    }

    /// Descending order expression.
    pub fn desc(self) -> OrderExpr {
        OrderExpr {
            expr: self.node,
            desc: true,
        }
    }

    /// Applies a SQL window specification to this expression.
    pub fn over(self, window: WindowSpec) -> Self {
        Self::new(ExprNode::Over {
            expr: Box::new(self.node),
            window,
        })
    }

    fn compare<R>(self, op: &'static str, rhs: R) -> Predicate
    where
        R: IntoExpr<T>,
    {
        Predicate::new(ExprNode::Binary {
            left: Box::new(self.node),
            op,
            right: Box::new(rhs.into_expr().node),
        })
    }

    fn arithmetic<R>(self, op: &'static str, rhs: R) -> Self
    where
        R: IntoExpr<T>,
    {
        Self::new(ExprNode::Binary {
            left: Box::new(self.node),
            op,
            right: Box::new(rhs.into_expr().node),
        })
    }

    fn null_check(&self, negated: bool) -> Predicate {
        Predicate::new(ExprNode::NullCheck {
            expr: Box::new(self.node.clone()),
            negated,
        })
    }

    fn range<L, U>(self, lower: L, upper: U, negated: bool) -> Predicate
    where
        L: IntoExpr<T>,
        U: IntoExpr<T>,
    {
        Predicate::new(ExprNode::Between {
            expr: Box::new(self.node),
            lower: Box::new(lower.into_expr().node),
            upper: Box::new(upper.into_expr().node),
            negated,
        })
    }
}

impl<T, R> std::ops::Add<R> for Expr<T>
where
    R: IntoExpr<T>,
{
    type Output = Self;

    fn add(self, rhs: R) -> Self::Output {
        self.arithmetic("+", rhs)
    }
}

impl<T, R> std::ops::Sub<R> for Expr<T>
where
    R: IntoExpr<T>,
{
    type Output = Self;

    fn sub(self, rhs: R) -> Self::Output {
        self.arithmetic("-", rhs)
    }
}

impl<T, R> std::ops::Mul<R> for Expr<T>
where
    R: IntoExpr<T>,
{
    type Output = Self;

    fn mul(self, rhs: R) -> Self::Output {
        self.arithmetic("*", rhs)
    }
}

impl<T, R> std::ops::Div<R> for Expr<T>
where
    R: IntoExpr<T>,
{
    type Output = Self;

    fn div(self, rhs: R) -> Self::Output {
        self.arithmetic("/", rhs)
    }
}

impl<T, R> std::ops::Rem<R> for Expr<T>
where
    R: IntoExpr<T>,
{
    type Output = Self;

    fn rem(self, rhs: R) -> Self::Output {
        self.arithmetic("%", rhs)
    }
}

impl Expr<bool> {
    pub(in crate::queries) fn into_predicate(self) -> Predicate {
        Predicate::new(self.node)
    }
}

/// Converts typed expressions or SQL-bindable Rust values into an AST expression.
/// Ordinary values are bound as parameters, just like [`crate::val`].
pub trait IntoExpr<T> {
    #[doc(hidden)]
    fn into_expr(self) -> Expr<T>;

    /// Widens the Rust result type without a SQL cast or a bind parameter.
    fn as_nullable(&self) -> Expr<Option<T>>
    where
        Self: Clone,
    {
        Expr::new(self.clone().into_expr().node)
    }
}

impl<T> IntoExpr<T> for Expr<T> {
    fn into_expr(self) -> Expr<T> {
        self
    }
}

impl<T> IntoExpr<T> for T
where
    T: Clone
        + for<'q> sqlx::Encode<'q, crate::commons::Database>
        + sqlx::Type<crate::commons::Database>
        + Send
        + Sync
        + 'static,
{
    fn into_expr(self) -> Expr<T> {
        super::api::val(self)
    }
}

impl IntoExpr<String> for &str {
    fn into_expr(self) -> Expr<String> {
        super::api::val(self.to_owned())
    }
}

impl IntoExpr<String> for &String {
    fn into_expr(self) -> Expr<String> {
        super::api::val(self.clone())
    }
}

/// References the proposed value of a typed column in an `update_if` predicate.
/// Planning rejects references outside the conflict predicate or to another table.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub fn excluded<T>(column: &super::handles::Column<T>) -> Expr<T> {
    use super::traits::IntoColumnRef as _;
    Expr::new(ExprNode::Excluded(column.into_column_ref()))
}

/// Converts projected source columns into a subquery predicate source.
pub trait IntoSourceColumn<T> {
    #[doc(hidden)]
    fn into_source_column(self) -> SourceColumnRef;
}

#[doc(hidden)]
pub fn in_list<T, L, I, V>(left: L, values: I) -> Predicate
where
    L: IntoExpr<T>,
    I: IntoIterator<Item = V>,
    V: IntoExpr<T>,
{
    Predicate::new(ExprNode::InList {
        left: Box::new(left.into_expr().node),
        values: values
            .into_iter()
            .map(|value| value.into_expr().node)
            .collect(),
        negated: false,
    })
}

/// Combines predicates in order with logarithmic tree depth and scratch space.
#[doc(hidden)]
pub fn balanced_or(
    predicates: impl IntoIterator<Item = Predicate>,
    empty: impl FnOnce() -> Predicate,
) -> Predicate {
    let mut levels: Vec<Option<Predicate>> = Vec::new();
    'predicates: for mut predicate in predicates {
        for level in &mut levels {
            match level.take() {
                Some(left) => predicate = left.or(predicate),
                None => {
                    *level = Some(predicate);
                    continue 'predicates;
                }
            }
        }
        levels.push(Some(predicate));
    }
    levels
        .into_iter()
        .rev()
        .flatten()
        .reduce(Predicate::or)
        .unwrap_or_else(empty)
}

#[doc(hidden)]
pub fn not_in_list<T, L, I, V>(left: L, values: I) -> Predicate
where
    L: IntoExpr<T>,
    I: IntoIterator<Item = V>,
    V: IntoExpr<T>,
{
    Predicate::new(ExprNode::InList {
        left: Box::new(left.into_expr().node),
        values: values
            .into_iter()
            .map(|value| value.into_expr().node)
            .collect(),
        negated: true,
    })
}

pub(crate) fn relation_exists(
    reference: ReferenceMeta,
    target: Table,
    predicate: Option<Predicate>,
    negated: bool,
) -> Predicate {
    Predicate::new(ExprNode::RelationExists {
        reference,
        target,
        predicate: predicate.map(|predicate| Box::new(predicate.node)),
        negated,
    })
}

pub(crate) fn relation_aggregate<T, V>(
    function: &'static str,
    reference: ReferenceMeta,
    target: Table,
    expr: Option<Expr<V>>,
) -> Expr<T> {
    Expr::new(ExprNode::RelationAggregate {
        function,
        reference,
        target,
        expr: expr.map(|expr| Box::new(expr.node)),
    })
}

pub(crate) fn many_to_many_exists(
    from_through: ReferenceMeta,
    through_to: ReferenceMeta,
    through: Table,
    target: Table,
    predicate: Option<Predicate>,
    negated: bool,
) -> Predicate {
    Predicate::new(ExprNode::ManyToManyExists {
        from_through,
        through_to,
        through,
        target,
        predicate: predicate.map(|predicate| Box::new(predicate.node)),
        negated,
    })
}

impl Predicate {
    pub(in crate::queries) fn new(node: ExprNode) -> Self {
        Self { node }
    }

    pub(in crate::queries) fn into_node(self) -> ExprNode {
        self.node
    }

    /// Negates this predicate with SQL `NOT`.
    pub fn negated(self) -> Self {
        std::ops::Not::not(self)
    }

    /// Combines two predicates with `AND`.
    pub fn and(self, rhs: Predicate) -> Self {
        Self::new(ExprNode::Bool {
            left: Box::new(self.node),
            op: "AND",
            right: Box::new(rhs.node),
        })
    }

    /// Combines two predicates with `OR`.
    pub fn or(self, rhs: Predicate) -> Self {
        Self::new(ExprNode::Bool {
            left: Box::new(self.node),
            op: "OR",
            right: Box::new(rhs.node),
        })
    }
}

impl std::ops::Not for Predicate {
    type Output = Self;

    fn not(self) -> Self::Output {
        Self::new(ExprNode::Unary {
            op: "NOT",
            expr: Box::new(self.node),
        })
    }
}
