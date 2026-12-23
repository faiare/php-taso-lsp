//! `Route::…->name('…')` で付けたルートの名前。
//!
//! 書かれたままで決まるものだけを集める。

use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use mago_syntax::cst::{
    Argument, ArgumentList, ArrayElement, BinaryOperator, Call, ClassLikeMemberSelector, Construct,
    Expression, Literal, MagicConstant, Node, Program,
};

use super::entries::{Named, elements, entries, string};
use crate::parse::TextRange;

const ACTIONS: [&str; 7] = [
    "index", "create", "store", "show", "edit", "update", "destroy",
];
/// `shallow` で、親の名前が付かなくなるもの。
const SHALLOW: [&str; 4] = ["show", "edit", "update", "destroy"];

/// 1 つのファイルに書かれたこと。
#[derive(Debug, Default)]
pub(super) struct Routes {
    /// 名前と、それを書いた場所。このファイルを読む所で付ける前置きは含まない。
    pub names: Vec<Named>,
    pub loads: Vec<Load>,
    /// 前置きを付けて読むが、どのファイルかが分からないものがある。
    pub loads_unknown: bool,
}

/// ほかのファイルを読む所。
#[derive(Debug)]
pub(super) struct Load {
    /// 中の名前の前に付くもの。分からなければ `None`。
    pub prefix: Option<Rc<str>>,
    pub path: PathBuf,
}

/// ファイル `path` のルート。`root` はアプリの場所。
pub(super) fn of_program(program: &Program, path: &Path, root: &Path) -> Routes {
    let paths = Paths {
        directory: path.parent().unwrap_or(root),
        root,
    };
    let mut found = Routes::default();
    // `group` の外側で付けた前置き。分からなければ `None`。
    let outside: Option<Rc<str>> = Some("".into());
    let mut rest = vec![(Node::Program(program), outside)];
    while let Some((node, prefix)) = rest.pop() {
        let chain = match node {
            Node::MethodCall(call) => {
                if matches!(&call.method, ClassLikeMemberSelector::Identifier(name) if name.value == b"withRouting")
                {
                    // `bootstrap/app.php` の `web: __DIR__.'/../routes/web.php'`。
                    let values = call.argument_list.arguments.iter().map(Argument::value);
                    for path in values.flat_map(|value| paths.all(value)) {
                        let prefix = prefix.clone();
                        found.loads.push(Load { prefix, path });
                    }
                }
                chain(call.object, &call.method, &call.argument_list)
            }
            Node::StaticMethodCall(call) if is_route(call.class) => {
                link(&call.method, &call.argument_list).map(|link| vec![link])
            }
            Node::Construct(construct) => {
                let loaded = match construct {
                    Construct::Include(construct) => Some(construct.value),
                    Construct::IncludeOnce(construct) => Some(construct.value),
                    Construct::Require(construct) => Some(construct.value),
                    Construct::RequireOnce(construct) => Some(construct.value),
                    _ => None,
                };
                if let Some(loaded) = loaded {
                    found.load(paths.one(loaded), &prefix);
                }
                None
            }
            _ => None,
        };
        let Some(chain) = chain else {
            node.visit_children(|child| rest.push((child, prefix.clone())));
            continue;
        };
        let route = Route::of(&chain, prefix);
        if let Some(group) = route.group {
            let Some(inside) = group.arguments.iter().last().map(Argument::value) else {
                continue;
            };
            if matches!(
                inside,
                Expression::Closure(_) | Expression::ArrowFunction(_)
            ) {
                rest.push((Node::Expression(inside), route.name));
                continue;
            }
            let loaded = paths.all(inside);
            if loaded.is_empty() {
                found.load(None, &route.name);
            }
            for path in loaded {
                found.load(Some(path), &route.name);
            }
        } else {
            route.collect(&mut found.names);
        }
    }
    found.names.sort_by_key(|(_, range)| range.start);
    found
}

impl Routes {
    fn load(&mut self, path: Option<PathBuf>, prefix: &Option<Rc<str>>) {
        match path {
            Some(path) => self.loads.push(Load {
                prefix: prefix.clone(),
                path,
            }),
            None => self.loads_unknown |= prefix.as_deref() != Some(""),
        }
    }
}

/// 書かれた式からパスを決める。
struct Paths<'a> {
    /// 書いたファイルのある場所。
    directory: &'a Path,
    root: &'a Path,
}

impl Paths<'_> {
    /// `value` か、その要素のパス。
    fn all(&self, value: &Expression) -> Vec<PathBuf> {
        let values = elements(value).filter_map(|element| match element {
            ArrayElement::Value(element) => self.one(element.value),
            _ => None,
        });
        self.one(value).into_iter().chain(values).collect()
    }

    fn one(&self, value: &Expression) -> Option<PathBuf> {
        let written = self.written(value)?;
        let mut path = PathBuf::new();
        for part in Path::new(&written).components() {
            match part {
                Component::ParentDir => {
                    path.pop();
                }
                Component::CurDir => {}
                part => path.push(part),
            }
        }
        path.is_absolute().then_some(path)
    }

    fn written(&self, value: &Expression) -> Option<String> {
        match value {
            Expression::Parenthesized(inner) => self.written(inner.expression),
            Expression::Literal(Literal::String(_)) => Some(string(value)?.0),
            Expression::MagicConstant(MagicConstant::Directory(_)) => {
                Some(self.directory.to_str()?.to_owned())
            }
            Expression::Binary(binary)
                if matches!(binary.operator, BinaryOperator::StringConcat(_)) =>
            {
                Some(self.written(binary.lhs)? + &self.written(binary.rhs)?)
            }
            Expression::Call(Call::Function(call)) => {
                let Expression::Identifier(name) = call.function else {
                    return None;
                };
                let base = match name.last_segment() {
                    b"base_path" => self.root.to_owned(),
                    b"app_path" => self.root.join("app"),
                    _ => return None,
                };
                let base = base.to_str()?;
                match call.argument_list.arguments.iter().next() {
                    Some(inner) => Some(format!("{base}/{}", self.written(inner.value())?)),
                    None => Some(base.to_owned()),
                }
            }
            _ => None,
        }
    }
}

type Link<'a> = (String, &'a ArgumentList<'a>);

/// `Route::` から始まる呼び出しの並び。先に呼ぶものから順に並べる。
fn chain<'a>(
    mut object: &'a Expression<'a>,
    method: &ClassLikeMemberSelector,
    list: &'a ArgumentList<'a>,
) -> Option<Vec<Link<'a>>> {
    let mut chain = vec![link(method, list)?];
    loop {
        match object {
            Expression::Call(Call::Method(call)) => {
                chain.push(link(&call.method, &call.argument_list)?);
                object = call.object;
            }
            Expression::Call(Call::StaticMethod(call)) if is_route(call.class) => {
                chain.push(link(&call.method, &call.argument_list)?);
                chain.reverse();
                return Some(chain);
            }
            _ => return None,
        }
    }
}

fn link<'a>(method: &ClassLikeMemberSelector, list: &'a ArgumentList<'a>) -> Option<Link<'a>> {
    let ClassLikeMemberSelector::Identifier(name) = method else {
        return None;
    };
    let name = String::from_utf8_lossy(name.value).to_ascii_lowercase();
    Some((name, list))
}

fn is_route(class: &Expression) -> bool {
    matches!(class, Expression::Identifier(name) if name.last_segment() == b"Route")
}

/// 1 つの並びから分かること。
struct Route<'a> {
    /// 付けた名前か、`group` の中の前置き。分からなければ `None`。
    name: Option<Rc<str>>,
    /// 最後に名前を付けた所。
    named: Option<TextRange>,
    group: Option<&'a ArgumentList<'a>>,
    resources: Vec<Named>,
    actions: Vec<&'static str>,
    /// 操作ごとに付けた名前。
    renamed: Vec<(String, Named)>,
    /// リソースの名前の代わり。
    base: Option<Named>,
    is_shallow: bool,
}

impl<'a> Route<'a> {
    fn of(chain: &[Link<'a>], prefix: Option<Rc<str>>) -> Self {
        let mut route = Self {
            name: prefix,
            named: None,
            group: None,
            resources: Vec::new(),
            actions: ACTIONS.to_vec(),
            renamed: Vec::new(),
            base: None,
            is_shallow: false,
        };
        for (method, list) in chain {
            let mut arguments = list.arguments.iter().map(Argument::value);
            let first = arguments.next();
            if !route.resources.is_empty() {
                route.option(method, first, arguments.next());
                continue;
            }
            match &**method {
                "name" | "as" => route.append(first.and_then(string)),
                "group" => {
                    route.group = Some(list);
                    for ((option, _), value) in first.into_iter().flat_map(entries) {
                        if option == "as" {
                            route.append(string(value));
                        }
                    }
                    return route;
                }
                "resource" | "apiresource" | "singleton" | "apisingleton" => {
                    route.resources.extend(first.and_then(string));
                    route.start(method, arguments.nth(1));
                }
                "resources" | "apiresources" | "singletons" | "apisingletons" => {
                    let resources = first.into_iter().flat_map(entries);
                    route.resources.extend(resources.map(|(name, _)| name));
                    route.start(method, arguments.next());
                }
                _ => {}
            }
        }
        route
    }

    fn append(&mut self, name: Option<Named>) {
        let outer = self.name.take();
        if let Some((name, range)) = name {
            self.name = outer.map(|outer| format!("{outer}{name}").into());
            self.named = Some(range);
        }
    }

    /// リソースを作る `method` を呼んだ後。
    fn start(&mut self, method: &str, options: Option<&Expression>) {
        if self.named.is_some() || self.resources.is_empty() {
            // `resource` の前に付けた前置きは、つなぎ方が違う。
            self.name = None;
        }
        if method.contains("singleton") {
            self.actions
                .retain(|action| ["show", "edit", "update"].contains(action));
        }
        if method.starts_with("api") {
            self.actions
                .retain(|action| !["create", "edit"].contains(action));
        }
        for ((option, _), value) in options.into_iter().flat_map(entries) {
            self.option(&option, Some(value), None);
        }
    }

    /// リソースの名前に関わる指定。
    fn option(&mut self, option: &str, value: Option<&Expression>, second: Option<&Expression>) {
        match option {
            "only" | "except" => match value.and_then(strings) {
                Some(names) => {
                    let is_named = |action: &&str| names.iter().any(|name| name == action);
                    self.actions
                        .retain(|action| is_named(action) == (option == "only"));
                }
                None => self.name = None,
            },
            "creatable" | "destroyable" => {
                let is_api = !self.actions.contains(&"edit");
                let added: &[&str] = if option == "destroyable" {
                    &["destroy"]
                } else if is_api {
                    &["store", "destroy"]
                } else {
                    &["create", "store", "destroy"]
                };
                let added = ACTIONS.iter().filter(|action| added.contains(action));
                self.actions.extend(added);
            }
            "names" => match value {
                Some(value) if string(value).is_some() => self.base = string(value),
                Some(value @ (Expression::Array(_) | Expression::LegacyArray(_))) => {
                    for ((action, _), value) in entries(value) {
                        self.rename(action, Some(value));
                    }
                }
                _ => self.name = None,
            },
            "name" => match value.and_then(string) {
                Some((action, _)) => self.rename(action, second),
                None => self.name = None,
            },
            "shallow" => match value {
                None | Some(Expression::Literal(Literal::True(_))) => self.is_shallow = true,
                Some(Expression::Literal(Literal::False(_))) => self.is_shallow = false,
                Some(_) => self.name = None,
            },
            "as" => self.name = None,
            _ => {}
        }
    }

    fn rename(&mut self, action: String, name: Option<&Expression>) {
        match name.and_then(string) {
            Some(name) => self.renamed.push((action, name)),
            None => self.name = None,
        }
    }

    fn collect(self, found: &mut Vec<Named>) {
        let Some(outer) = self.name else {
            return;
        };
        if self.resources.is_empty() {
            found.extend(self.named.map(|range| (outer.to_string(), range)));
            return;
        }
        for (resource, written) in &self.resources {
            // `/` の前は、URL だけに付く。
            let resource = resource.rsplit('/').next().unwrap_or_default();
            for action in &self.actions {
                let mut renamed = self.renamed.iter().rev();
                if let Some((_, (name, range))) = renamed.find(|(of, _)| of == action) {
                    found.push((format!("{outer}{name}"), *range));
                    continue;
                }
                let (name, range) = match &self.base {
                    Some((name, range)) => (&**name, *range),
                    None if self.is_shallow && SHALLOW.contains(action) => {
                        (resource.rsplit('.').next().unwrap_or_default(), *written)
                    }
                    None => (resource, *written),
                };
                found.push((format!("{outer}{name}.{action}"), range));
            }
        }
    }
}

/// 1 つの文字列か、文字列の配列。
fn strings(value: &Expression) -> Option<Vec<String>> {
    if let Some((name, _)) = string(value) {
        return Some(vec![name]);
    }
    if !matches!(value, Expression::Array(_) | Expression::LegacyArray(_)) {
        return None;
    }
    let names = elements(value).map(|element| match element {
        ArrayElement::Value(element) => Some(string(element.value)?.0),
        _ => None,
    });
    names.collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use mago_allocator::LocalArena;

    use crate::parse::parse;

    #[track_caller]
    fn check(source: &str, expected: &[&str]) {
        let source = format!("<?php {source}");
        let arena = LocalArena::new();
        let program = parse(&arena, source.as_bytes());
        let found = super::of_program(program, Path::new("/app/routes/web.php"), Path::new("/app"));
        let found: Vec<_> = found.names.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(found, expected, "{source}");
    }

    #[test]
    fn names_are_joined_with_their_groups() {
        check(
            "Route::get('/', 'a')->middleware('web')->name('home');",
            &["home"],
        );
        check("Route::name('home')->get('/', 'a');", &["home"]);
        check(
            "Route::name('admin.')->prefix('admin')->group(function () {
                Route::get('/', 'a')->name('top');
                Route::group(['as' => 'user.'], fn () => Route::get('/u', 'a')->name('list'));
                Route::get('/x', 'a');
            }); Route::get('/y', 'a')->name('y');",
            &["admin.top", "admin.user.list", "y"],
        );
        // 前置きが分からなければ、中の名前も分からない。
        check(
            "Route::name($a)->group(function () { Route::get('/', 'a')->name('b'); });",
            &[],
        );
        check("$user->name('a'); Other::get('/')->name('b');", &[]);
    }

    #[test]
    fn resources_have_a_name_for_each_action() {
        check(
            "Route::apiResource('blog/posts', C::class);",
            &[
                "posts.index",
                "posts.store",
                "posts.show",
                "posts.update",
                "posts.destroy",
            ],
        );
        check(
            "Route::resource('a', C::class)->only(['index', 'show']);",
            &["a.index", "a.show"],
        );
        check(
            "Route::resource('a', C::class, ['except' => ['create', 'store', 'edit', 'update', 'destroy']]);",
            &["a.index", "a.show"],
        );
        check(
            "Route::resource('a', C::class)->only('show')->names('b');",
            &["b.show"],
        );
        check(
            "Route::resource('a', C::class)->only(['index', 'show'])->names(['show' => 'b']);",
            &["a.index", "b"],
        );
        check("Route::resource('a', C::class)->names($names);", &[]);
        check(
            "Route::resource('a', C::class)->only('show')->name('show', 'c');",
            &["c"],
        );
        check(
            "Route::resource('a.b', C::class)->only(['index', 'show'])->shallow();",
            &["a.b.index", "b.show"],
        );
        check(
            "Route::resource('a.b', C::class, ['only' => 'show', 'shallow' => true]);",
            &["b.show"],
        );
        check(
            "Route::resources(['a' => A::class, 'b' => B::class], ['only' => ['index']]);",
            &["a.index", "b.index"],
        );
        check(
            "Route::singleton('a', C::class);",
            &["a.show", "a.edit", "a.update"],
        );
        check(
            "Route::apiSingleton('a', C::class)->creatable();",
            &["a.show", "a.update", "a.store", "a.destroy"],
        );
        check("Route::resource('a', C::class)->only($only);", &[]);
    }

    #[test]
    fn other_files_are_loaded_with_their_prefix() {
        let source = "<?php
            Route::name('a.')->group(base_path('routes/a.php'));
            Route::name('b.')->group(function () { require __DIR__.'/b.php'; });
            Route::middleware('c')->group([__DIR__.'/../more/c.php']);
            Route::group(['as' => 'd.'], base_path() . '/routes/d.php');";
        let read = |source: &str| {
            let arena = LocalArena::new();
            let program = parse(&arena, source.as_bytes());
            super::of_program(program, Path::new("/app/routes/web.php"), Path::new("/app"))
        };
        let found = read(source);
        let mut loads: Vec<_> = found
            .loads
            .iter()
            .map(|load| (load.path.to_str().unwrap(), load.prefix.as_deref().unwrap()))
            .collect();
        loads.sort_unstable();
        assert_eq!(
            loads,
            [
                ("/app/more/c.php", ""),
                ("/app/routes/a.php", "a."),
                ("/app/routes/b.php", "b."),
                ("/app/routes/d.php", "d."),
            ]
        );
        assert!(!found.loads_unknown);
        assert!(read("<?php Route::name('a.')->group($file);").loads_unknown);
        assert!(!read("<?php Route::prefix('a')->group($file);").loads_unknown);
    }
}
