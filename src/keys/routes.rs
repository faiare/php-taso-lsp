//! `Route::…->name('…')` で付けたルートの名前。
//!
//! 書かれたままで決まるものだけを集める。別のファイルを読む `group` に付けた前置きは、分からない。

use std::rc::Rc;

use mago_syntax::cst::{
    Argument, ArgumentList, ArrayElement, Call, ClassLikeMemberSelector, Expression, Node, Program,
};

use super::entries::{elements, entries, string};
use crate::parse::TextRange;

const ACTIONS: [&str; 7] = [
    "index", "create", "store", "show", "edit", "update", "destroy",
];

/// 名前と、それを書いた場所。
pub(super) fn names(program: &Program) -> Vec<(String, TextRange)> {
    let mut found = Vec::new();
    // `group` の外側で付けた前置き。分からなければ `None`。
    let outside: Option<Rc<str>> = Some("".into());
    let mut rest = vec![(Node::Program(program), outside)];
    while let Some((node, prefix)) = rest.pop() {
        let chain = match node {
            Node::MethodCall(call) => chain(call.object, &call.method, &call.argument_list),
            Node::StaticMethodCall(call) if is_route(call.class) => {
                link(&call.method, &call.argument_list).map(|link| vec![link])
            }
            _ => None,
        };
        let Some(chain) = chain else {
            node.visit_children(|child| rest.push((child, prefix.clone())));
            continue;
        };
        let route = Route::of(&chain, prefix);
        if let Some(group) = route.group {
            let arguments = group.arguments.iter();
            let arguments = arguments.map(|argument| Node::Expression(argument.value()));
            rest.extend(arguments.map(|argument| (argument, route.name.clone())));
            continue;
        }
        let Some(name) = route.name else {
            continue;
        };
        if let Some((resource, range)) = route.resource {
            let actions = route.actions.iter();
            found.extend(actions.map(|action| (format!("{name}{resource}.{action}"), range)));
        } else if let Some(range) = route.named {
            found.push((name.to_string(), range));
        }
    }
    found.sort_by_key(|(_, range)| range.start);
    found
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
    resource: Option<(String, TextRange)>,
    actions: Vec<&'static str>,
}

impl<'a> Route<'a> {
    fn of(chain: &[Link<'a>], prefix: Option<Rc<str>>) -> Self {
        let mut route = Self {
            name: prefix,
            named: None,
            group: None,
            resource: None,
            actions: ACTIONS.to_vec(),
        };
        for (method, list) in chain {
            let mut arguments = list.arguments.iter().map(Argument::value);
            let first = arguments.next();
            match &**method {
                "name" | "as" => {
                    // リソースのすべての名前を変えるか、`resource` の前に付けた、つなぎ方の違う前置き。
                    let name = first.and_then(string).filter(|_| route.resource.is_none());
                    route.append(name);
                }
                "group" => {
                    route.group = Some(list);
                    for ((option, _), value) in
                        first.into_iter().flat_map(|options| entries(options))
                    {
                        if option == "as" {
                            route.append(string(value));
                        }
                    }
                    return route;
                }
                "resource" | "apiresource" => {
                    if method == "apiresource" {
                        route
                            .actions
                            .retain(|action| !["create", "edit"].contains(action));
                    }
                    route.resource = first.and_then(string).map(|(name, range)| {
                        // `/` の前は、URL だけに付く。
                        (
                            name.rsplit('/').next().unwrap_or_default().to_owned(),
                            range,
                        )
                    });
                    if route.named.is_some() || route.resource.is_none() {
                        route.name = None;
                    }
                    for ((option, _), value) in arguments
                        .nth(1)
                        .into_iter()
                        .flat_map(|options| entries(options))
                    {
                        route.limit(&option, Some(value));
                    }
                }
                method => route.limit(method, first),
            }
        }
        route
    }

    fn append(&mut self, name: Option<(String, TextRange)>) {
        let outer = self.name.take();
        if let Some((name, range)) = name {
            self.name = outer.map(|outer| format!("{outer}{name}").into());
            self.named = Some(range);
        }
    }

    /// リソースの、名前に関わる指定。
    fn limit(&mut self, option: &str, value: Option<&Expression>) {
        if self.resource.is_none() {
            return;
        }
        let is_only = match option {
            "only" => true,
            "except" => false,
            "names" | "as" => {
                self.name = None;
                return;
            }
            _ => return,
        };
        let Some(value) = value else {
            return;
        };
        let names: Option<Vec<String>> = match value {
            Expression::Array(_) | Expression::LegacyArray(_) => {
                let names = elements(value).map(|element| match element {
                    ArrayElement::Value(element) => Some(string(element.value)?.0),
                    _ => None,
                });
                names.collect()
            }
            value => string(value).map(|(name, _)| vec![name]),
        };
        match names {
            Some(names) => {
                let is_named = |action: &&str| names.iter().any(|name| name == action);
                self.actions.retain(|action| is_named(action) == is_only);
            }
            None => self.name = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;

    use crate::parse::parse;

    #[track_caller]
    fn check(source: &str, expected: &[&str]) {
        let source = format!("<?php {source}");
        let arena = LocalArena::new();
        let found = super::names(parse(&arena, source.as_bytes()));
        let found: Vec<_> = found.iter().map(|(name, _)| name.as_str()).collect();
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
        check("Route::resource('a', C::class)->names('b');", &[]);
        check("Route::resource('a', C::class)->only($only);", &[]);
    }
}
