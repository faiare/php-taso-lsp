//! Symfony と Doctrine の規則のうち、サンプルのアプリ（`fixtures/symfony`）に正解を書いていないもの。
//!
//! 索引はサンプルのもので、Symfony と Doctrine のソースは本物。そこに、試すコードを 1 ファイルずつ足す。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::folders::Folders;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::index_directory;
use php_taso_lsp::references::{Location, Project, find};
use php_taso_lsp::rename::rename;
use php_taso_lsp::types::Type;

static SAMPLE: LazyLock<Index> = LazyLock::new(|| {
    assert!(
        root().join("vendor/autoload.php").exists(),
        "先に composer install --working-dir=tests/fixtures/symfony を実行する"
    );
    index_directory(&root()).unwrap()
});

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/symfony")
}

#[derive(Default)]
struct Shown {
    types: Vec<String>,
    symbols: Vec<(TextRange, String)>,
}

impl Observer for Shown {
    fn call(&mut self, _: TextRange, name: &str, arguments: &[Type]) {
        if name == "show" {
            self.types.extend(arguments.iter().map(ToString::to_string));
        }
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        let shown = symbol.map_or_else(|| "?".to_owned(), ToString::to_string);
        self.symbols.push((range, shown));
    }
}

/// `index` にファイルを足し、最初のものを評価する。
fn tried(mut index: Index, files: &[(&str, &str)]) -> Shown {
    for (path, source) in files {
        let source = format!("<?php {source}");
        let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
        index.set(root().join(path), summary);
    }
    let source = format!("<?php {}", files[0].1);
    let mut shown = Shown::default();
    analyze(
        parse(&LocalArena::new(), source.as_bytes()),
        &index,
        &mut shown,
    );
    shown
}

const TRIED: &str = "src/Tried.php";

/// `show(...)` に渡した値の型。
#[track_caller]
fn types(files: &[(&str, &str)], expected: &[&str]) {
    let shown = tried(SAMPLE.clone(), files);
    assert_eq!(shown.types, expected, "{}", files[0].1);
}

/// 印 `‹名前›` の指すもの。知らせてこなければ `-`。
#[track_caller]
fn points(files: &[(&str, &str)], expected: &[&str]) {
    let (path, marked) = files[0];
    let mut names = Vec::new();
    for (at, _) in marked.match_indices('‹') {
        let length = marked[at..].find('›').unwrap() - '‹'.len_utf8();
        let start = "<?php ".len() + unmarked(&marked[..at]).len();
        names.push(TextRange::at(start, length));
    }
    let source = unmarked(marked);
    let mut files = files.to_vec();
    files[0] = (path, &source);
    let shown = tried(SAMPLE.clone(), &files);
    let found: Vec<_> = names
        .iter()
        .map(|name| {
            let mut symbols = shown.symbols.iter().filter(|(range, _)| range == name);
            symbols.next_back().map_or("-", |(_, symbol)| symbol)
        })
        .collect();
    assert_eq!(found, expected, "{marked}");
}

fn unmarked(source: &str) -> String {
    source.replace(['‹', '›'], "")
}

const USES: &str = r"namespace App\Tried;
    use App\Entity\{Book, Loan, Member};
    use Doctrine\ORM\Mapping as ORM;
    use Doctrine\ORM\{EntityManagerInterface, EntityRepository};
    use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
    use Doctrine\Persistence\ManagerRegistry;
    use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
    use Symfony\Component\Routing\Attribute\Route;
    ";

#[track_caller]
fn types_of(source: &str, expected: &[&str]) {
    types(&[(TRIED, &format!("{USES}{source}"))], expected);
}

#[track_caller]
fn points_of(source: &str, expected: &[&str]) {
    points(&[(TRIED, &format!("{USES}{source}"))], expected);
}

#[test]
fn repositories_come_from_the_entity() {
    types_of(
        "function f(EntityManagerInterface $m, ManagerRegistry $r, string $class) {
            show($m->getRepository(Book::class), $r->getRepository(Book::class));
            show($m->getRepository(Loan::class), $r->getRepository(Loan::class));
            show($m->getRepository(\\DateTime::class), $m->getRepository($class));
        }",
        &[
            r"App\Repository\BookRepository",
            r"App\Repository\BookRepository",
            r"Doctrine\ORM\EntityRepository<App\Entity\Loan>",
            r"Doctrine\ORM\EntityRepository<App\Entity\Loan>",
            r"Doctrine\ORM\EntityRepository<DateTime>",
            r"Doctrine\ORM\EntityRepository",
        ],
    );
}

#[test]
fn repositories_are_inherited_only_from_mapped_superclasses() {
    types_of(
        "#[ORM\\MappedSuperclass(repositoryClass: Shared::class)] abstract class Base {}
        class Unmapped extends Base {}
        #[ORM\\Entity] class Child extends Unmapped {}
        #[ORM\\Entity(readOnly: true)] class Grandchild extends Child {}
        #[ORM\\Entity('App\\Tried\\Own')] class Other extends Base {}
        /** @template T of object @extends EntityRepository<T> */ class Shared extends EntityRepository {}
        /** @extends EntityRepository<Other> */ class Own extends EntityRepository {}
        function f(EntityManagerInterface $m) {
            show($m->getRepository(Child::class), $m->getRepository(Child::class)->find(1));
            show($m->getRepository(Grandchild::class), $m->getRepository(Other::class));
        }",
        &[
            r"App\Tried\Shared<App\Tried\Child>",
            r"?App\Tried\Child",
            r"Doctrine\ORM\EntityRepository<App\Tried\Grandchild>",
            r"App\Tried\Own",
        ],
    );
}

#[test]
fn repositories_without_type_arguments_know_their_entity() {
    let source = "class Plain extends ServiceEntityRepository {
            function __construct(ManagerRegistry $r) { parent::__construct($r, Tag::class); }
            function all() { show($this->findAll()); return $this->findBy(['‹name›' => 1]); }
        }
        class Bare extends EntityRepository {}
        class Unknown extends ServiceEntityRepository {}
        #[ORM\\Entity(repositoryClass: Plain::class)] class Tag { public string $name; }
        #[ORM\\Entity(repositoryClass: Bare::class)] class Label { public string $name; }
        function f(Plain $p, Unknown $u, EntityManagerInterface $m) {
            show($p->find(1), $p->findOneBy(['‹name›' => 1]), $u->find(1));
            show($m->getRepository(Tag::class), $m->getRepository(Label::class)->findOneBy(['‹name›' => 1]));
            $u->findOneBy(['‹name›' => 1]);
        }";
    types_of(
        &unmarked(source),
        &[
            r"array<int,App\Tried\Tag>",
            r"?App\Tried\Tag",
            r"?App\Tried\Tag",
            "<missing>",
            r"App\Tried\Plain",
            r"?App\Tried\Label",
        ],
    );
    points_of(
        source,
        &[
            r"App\Tried\Tag::$name",
            r"App\Tried\Tag::$name",
            r"App\Tried\Label::$name",
            "-",
        ],
    );
}

#[test]
fn criteria_name_the_properties_of_the_entity() {
    points_of(
        "/** @method Tag|null findOneBy(array $criteria, ?array $orderBy = null) */
        class Tags extends ServiceEntityRepository {
            function __construct(ManagerRegistry $r) { parent::__construct($r, Tag::class); }
        }
        #[ORM\\Embeddable] class Place { public string $city; }
        #[ORM\\Entity] class Tag { public ?Place $place; private $id; }
        class NotOne { function findBy(array $criteria) {} }
        function f(\\App\\Repository\\BookRepository $b, ?Tags $t, NotOne $n, $x) {
            $b->findBy(['‹title›' => 'title', 'x' => ['‹id›' => 1]], orderBy: ['‹genre›' => 'ASC']);
            $b->findBy(limit: 1, criteria: ['‹nothing›' => 1, '‹label›' => 1]);
            $b->count(['‹title›' => 1]);
            $t?->findOneBy(['‹place›.‹city›' => 1], ['‹id›' => 'ASC']);
            $n->findBy(['‹title›' => 1]); $x->findBy(['‹title›' => 1]);
        }",
        &[
            r"App\Entity\Book::$title",
            "-",
            r"App\Entity\Concerns\Shelved::$genre",
            "-",
            r"App\Entity\Concerns\Labelled::$label",
            r"App\Entity\Book::$title",
            r"App\Tried\Tag::$place",
            r"App\Tried\Place::$city",
            r"App\Tried\Tag::$id",
            "-",
            "-",
        ],
    );
}

#[test]
fn associations_name_the_properties_of_the_other_side() {
    points_of(
        "trait Tagged {
            #[ORM\\ManyToMany(Tag::class, '‹posts›', indexBy: '‹name›'), ORM\\OrderBy(['‹name›' => 'ASC', '‹gone›' => 'ASC'])]
            public $tags;
        }
        class Tag {
            public string $name;
            #[ORM\\ManyToMany('App\\Tried\\Post', inversedBy: '‹tags›')] public $posts;
            #[ORM\\OneToOne(mappedBy: '‹tag›')] public ?Post $first { get => null; }
            #[ORM\\OneToMany(mappedBy: '‹tag›')] public \\Doctrine\\Common\\Collections\\Collection $unknown;
        }
        class Post { use Tagged; public Tag $tag; public $posts; }
        class NotMapped { #[Other(targetEntity: Tag::class, mappedBy: '‹name›')] public $a; }",
        &[
            r"App\Tried\Tag::$posts",
            r"App\Tried\Tag::$name",
            r"App\Tried\Tag::$name",
            "-",
            r"App\Tried\Tagged::$tags",
            r"App\Tried\Post::$tag",
            "-",
            "-",
        ],
    );
}

#[test]
fn attributes_of_the_class_name_its_properties() {
    points_of(
        "use Symfony\\Bridge\\Doctrine\\Validator\\Constraints\\UniqueEntity;
        #[UniqueEntity(fields: ['‹slug›', '‹gone›'], message: '‹slug›', errorPath: '‹title›', ignoreNull: ['‹slug›'])]
        #[ORM\\Index(name: '‹title›', columns: ['‹title›'], fields: ['‹title›']), ORM\\UniqueConstraint(fields: ['‹slug›'])]
        class Post { public $slug; public $title; }
        #[UniqueEntity(['‹code›' => '‹slug›'], entityClass: Post::class, errorPath: '‹code›')]
        class PostInput { public $code; public $slug; }
        #[UniqueEntity('‹slug›', entityClass: Post::class)]
        class Unclear { public $slug; }",
        &[
            r"App\Tried\Post::$slug",
            "-",
            "-",
            r"App\Tried\Post::$title",
            r"App\Tried\Post::$slug",
            "-",
            "-",
            r"App\Tried\Post::$title",
            r"App\Tried\Post::$slug",
            r"App\Tried\PostInput::$code",
            r"App\Tried\Post::$slug",
            r"App\Tried\PostInput::$code",
            "-",
        ],
    );
}

#[test]
fn map_entity_names_the_properties_of_the_argument() {
    points_of(
        "use Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity;
        class C {
            function a(#[MapEntity(mapping: ['‹title›' => '‹title›'])] ?Book $book) {}
            function b(#[MapEntity(class: Loan::class, mapping: ['x' => '‹borrower›'])] $loan, #[MapEntity(mapping: ['x' => '‹title›'])] $unknown) {}
        }",
        &[
            "-",
            r"App\Entity\Book::$title",
            r"App\Entity\Loan::$borrower",
            "-",
        ],
    );
}

#[test]
fn subscribers_and_listeners_name_their_methods() {
    points_of(
        "use Symfony\\Component\\EventDispatcher\\EventSubscriberInterface;
        use Symfony\\Component\\EventDispatcher\\Attribute\\AsEventListener;
        abstract class Base implements EventSubscriberInterface { function inherited() {} }
        #[AsEventListener('a', '‹one›'), AsEventListener(event: '‹one›', method: '‹gone›')]
        final class S extends Base {
            static function getSubscribedEvents(): array {
                if (X) { return ['one' => '‹one›', 'b' => ['‹two›', 10], 'c' => [['‹one›'], ['‹inherited›', 5], ['method' => '‹two›', 'priority' => 1]]]; }
                $f = function () { return ['a' => '‹one›']; };
                return ['‹one›' => ['method' => '‹two›', 'priority' => 5], 'd' => '‹gone›', 'e' => []];
            }
            function one() {} function two() {}
        }
        class NotOne { static function getSubscribedEvents() { return ['a' => '‹one›']; } function one() {} }",
        &[
            r"App\Tried\S::one",
            "-",
            "-",
            r"App\Tried\S::one",
            r"App\Tried\S::two",
            r"App\Tried\S::one",
            r"App\Tried\Base::inherited",
            r"App\Tried\S::two",
            "-",
            "-",
            r"App\Tried\S::two",
            "-",
            "-",
        ],
    );
}

#[test]
fn controllers_are_named_by_strings() {
    points_of(
        "use Symfony\\Component\\Routing\\Loader\\Configurator\\RoutingConfigurator;
        class C extends AbstractController {
            #[Route('/a')] function a() {
                $this->forward(D::class.'::‹b›'); $this->forward('App\\Tried\\D::‹b›');
                $this->redirectToRoute(self::class.'::‹a›'); $this->generateUrl('App\\\\Tried\\\\C::‹a›');
                $this->redirectToRoute('‹a›'); $this->render('App\\Tried\\D::‹b›');
            }
        }
        class D { function b() {} }
        return function (RoutingConfigurator $routes) {
            $routes->add('b', '/b')->controller([D::class, '‹b›']);
            $routes->add('c', '/c')->controller([D::class, '‹gone›']);
        };",
        &[
            r"App\Tried\D::b",
            r"App\Tried\D::b",
            r"App\Tried\C::a",
            r"App\Tried\C::a",
            "-",
            "-",
            r"App\Tried\D::b",
            "-",
        ],
    );
}

#[test]
fn services_are_known_by_their_class() {
    types_of(
        "class Own implements \\Psr\\Container\\ContainerInterface { function get(string $id): Loan {} function has(string $id): bool {} }
        function f(\\Psr\\Container\\ContainerInterface $p, \\Symfony\\Component\\DependencyInjection\\ContainerInterface $c, Own $o) {
            show($p->get(Book::class), $c->get(Book::class), $o->get(Book::class), $p->get('App\\Entity\\Book'), $p->get(Gone::class));
        }",
        &[
            r"App\Entity\Book",
            r"App\Entity\Book",
            r"App\Entity\Loan",
            "mixed",
            "mixed",
        ],
    );
}

#[test]
fn helpers_of_commands_are_known_by_their_name() {
    types_of(
        "class C extends \\Symfony\\Component\\Console\\Command\\Command {
            function f() { show($this->getHelper('question'), $this->getHelper('other')); }
        }",
        &[
            r"Symfony\Component\Console\Helper\QuestionHelper",
            r"Symfony\Component\Console\Helper\HelperInterface",
        ],
    );
}

const USER: &str = r"namespace App\Tried;
    class C extends \Symfony\Bundle\FrameworkBundle\Controller\AbstractController { function f() { show($this->getUser()); } }";
const UNKNOWN_USER: &str = r"?Symfony\Component\Security\Core\User\UserInterface";

/// `config/packages/app.php` を `config` に置き換えたときの、利用者の型。
#[track_caller]
fn user(config: &str, expected: &str) {
    types(
        &[(TRIED, USER), ("config/packages/app.php", config)],
        &[expected],
    );
}

#[test]
fn users_come_from_the_configuration() {
    let entity =
        |class: &str| format!("['a' => ['entity' => ['class' => {class}, 'property' => 'email']]]");
    let (member, book) = (
        entity(r"\App\Entity\Member::class"),
        entity(r"'App\Entity\Book'"),
    );
    let member_type = r"?App\Entity\Member";
    let app =
        r"use Symfony\Component\DependencyInjection\Loader\Configurator\App; return App::config";
    user(
        &format!("{app}(['security' => ['providers' => {member}]]);"),
        member_type,
    );
    user(
        &format!("return ['security' => ['providers' => {member}]];"),
        member_type,
    );
    user(
        &format!(
            "{app}(['security' => ['providers' => {member}], 'when@test' => ['security' => ['providers' => {book}]]]);"
        ),
        UNKNOWN_USER,
    );
    // ほかの方法を並べるだけのものは、利用者の種類を増やさない。
    let chain = member.replace("['a'", "['all' => ['chain' => ['providers' => ['a']]], 'a'");
    user(
        &format!("return ['security' => ['providers' => {chain}]];"),
        member_type,
    );
    let memory = member.replace("['a'", "['m' => ['memory' => null], 'a'");
    user(
        &format!("return ['security' => ['providers' => {memory}]];"),
        UNKNOWN_USER,
    );
    user("return [];", UNKNOWN_USER);
    // アプリの設定でないファイルは読まない。
    types(
        &[
            (TRIED, USER),
            (
                "tests/config.php",
                &format!("return ['security' => ['providers' => {book}]];"),
            ),
        ],
        &[member_type],
    );
}

#[test]
fn providers_name_the_property_of_the_user() {
    points(
        &[(
            "config/packages/security.php",
            r"use App\Entity\Member;
            use Symfony\Component\DependencyInjection\Loader\Configurator\App;
            return App::config(['when@dev' => ['security' => ['providers' => ['a' => ['entity' => ['property' => '‹email›', 'class' => Member::class]]]]]]);",
        )],
        &[r"App\Entity\Member::$email"],
    );
}

/// `symfony/form` はサンプルに入れていないので、規則の使う宣言だけを書く。
const FORMS: (&str, &str) = (
    "vendor/symfony/form/Forms.php",
    r"namespace Symfony\Component\Form;
    interface FormTypeInterface {}
    abstract class AbstractType implements FormTypeInterface { public function configureOptions($resolver) {} }
    interface FormInterface { public function getData(): mixed; public function handleRequest(mixed $request = null): static; public function get(string $name): self; }
    interface FormFactoryInterface { public function create(string $type = '', mixed $data = null, array $options = []): FormInterface; }",
);

#[test]
fn forms_know_their_data() {
    let source = format!(
        "{USES} use Symfony\\Component\\Form\\AbstractType;
        class BookType extends AbstractType {{ function configureOptions($resolver) {{ $resolver->setDefaults(['data_class' => Book::class]); }} }}
        class LoanType extends AbstractType {{ function configureOptions($resolver) {{ $resolver->setDefault('data_class', Loan::class); }} }}
        class PlainType extends AbstractType {{}}
        class NoneType extends BookType {{ function configureOptions($resolver) {{ $resolver->setDefaults(['data_class' => null]); }} }}
        class C extends AbstractController {{
            function f(Book $book, ?Book $maybe, \\Symfony\\Component\\Form\\FormFactoryInterface $factory, $x) {{
                $form = $this->createForm(BookType::class);
                show($form->handleRequest($x)->getData(), $form->get('title')->getData());
                show($this->createForm(BookType::class, $book)->getData(), $this->createForm(PlainType::class, $maybe)->getData());
                show($factory->create(LoanType::class, null)->getData(), $this->createForm(PlainType::class)->getData());
                show($this->createForm(NoneType::class)->getData(), $this->createForm(BookType::class, $x)->getData());
                show($this->createForm(BookType::class, null, ['data_class' => Loan::class])->getData());
            }}
        }}"
    );
    types(
        &[(TRIED, &source), FORMS],
        &[
            r"?App\Entity\Book",
            "mixed",
            r"App\Entity\Book",
            r"?App\Entity\Book",
            r"?App\Entity\Loan",
            "mixed",
            "mixed",
            "mixed",
            "mixed",
        ],
    );
}

#[test]
fn doctrine_works_without_symfony() {
    let mut index = Index::default();
    let doctrine = SAMPLE
        .paths()
        .filter(|path| path.starts_with(root().join("vendor/doctrine")));
    let entities = SAMPLE
        .paths()
        .filter(|path| path.starts_with(root().join("src/Entity")));
    for path in doctrine.chain(entities) {
        let source = std::fs::read(path).unwrap();
        index.set(path.into(), summarize(parse(&LocalArena::new(), &source)));
    }
    let source = format!(
        "{USES} function f(EntityManagerInterface $m) {{ show($m->getRepository(Loan::class)->findOneBy(['borrower' => 1])); }}"
    );
    let shown = tried(index, &[(TRIED, &source)]);
    assert_eq!(shown.types, [r"?App\Entity\Loan"]);
    let mut symbols = shown.symbols.iter().map(|(_, symbol)| &**symbol);
    assert!(symbols.any(|symbol| symbol == r"App\Entity\Loan::$borrower"));
}

/// 文字列の中の名前も、参照として見つかり、改名で書き換わること。
#[test]
fn strings_are_found_and_renamed() {
    let source = format!(
        "<?php {USES}
        #[ORM\\Index(fields: ['name'])]
        class Tag {{
            public string $name;
            #[ORM\\OneToMany(targetEntity: Item::class, mappedBy: 'tag'), ORM\\OrderBy(['name' => 'ASC'])] public $items;
        }}
        class Item {{ public string $name; public Tag $tag; }}
        /** @extends ServiceEntityRepository<Tag> */ class Tags extends ServiceEntityRepository {{}}
        function f(Tags $t, $x) {{ $t->findBy(['name' => 'name'], ['name' => 'ASC']); $x->findBy(['name' => 1]); }}"
    );
    let path = root().join(TRIED);
    let mut index = SAMPLE.clone();
    index.set(
        path.clone(),
        summarize(parse(&LocalArena::new(), source.as_bytes())),
    );
    let cancelled = AtomicBool::new(false);
    let project = Project {
        index: &index,
        folders: &Folders::new([root()]),
        read: &|file| {
            if file == path {
                Some(source.clone().into_bytes())
            } else {
                std::fs::read(file).ok()
            }
        },
        cancelled: &cancelled,
    };
    // `name` の現れる順。
    let places: Vec<usize> = source.match_indices("name").map(|(at, _)| at).collect();
    let order = |found: &[Location]| -> Vec<usize> {
        let found = found.iter().filter(|place| place.path == path);
        found
            .map(|place| {
                let at = place.range.start as usize;
                places.iter().position(|start| *start == at).unwrap()
            })
            .collect()
    };
    let name = |class: &str| Symbol::Property {
        class: format!(r"App\Tried\{class}").into(),
        name: "name".into(),
    };
    // 0 は `namespace`。
    let tag = find(&project, &path, &name("Tag")).unwrap();
    assert_eq!(order(&tag.declarations), [2]);
    assert_eq!(order(&tag.references), [1, 5, 7]);
    // 相手の分からないもの。値の `'name'`（6）は、名前ではない。
    assert_eq!(order(&tag.maybe), [8]);
    let item = find(&project, &path, &name("Item")).unwrap();
    assert_eq!(order(&item.references), [3]);
    assert_eq!(order(&item.maybe), [8]);

    let renamed = rename(&project, &path, &name("Tag"), "title").unwrap();
    assert_eq!(order(&renamed.edits), [1, 2, 5, 7]);
    assert_eq!(order(&renamed.maybe), [8]);
}
