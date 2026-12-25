// Ported from Doctrine Inflector (MIT, Copyright (c) 2006-2015 Doctrine Project): src/Rules/English @ 2.1.1
//! モデルの名前から、表の名前を決める規則。

/// `UserProfile` を `user_profile` にする（`Str::snake`）。
pub(super) fn snake(name: &str) -> String {
    let mut snake = String::new();
    for character in name.chars() {
        if character.is_ascii_uppercase() && !snake.is_empty() {
            snake.push('_');
        }
        snake.extend(character.to_lowercase());
    }
    snake
}

/// モデル `class`（名前空間を含まない）の、書かれていない表の名前。
pub(super) fn table(class: &str) -> String {
    let last = class.rfind(|c: char| c.is_ascii_uppercase()).unwrap_or(0);
    let (rest, word) = class.split_at(last);
    snake(&format!("{rest}{}", plural(word)))
}

/// 中間の表のモデル `class` の、書かれていない表の名前。単数にする規則は持たないので、複数形かもしれない
/// 名前では `None`。
pub(super) fn pivot_table(class: &str) -> Option<String> {
    let lower = class.to_ascii_lowercase();
    let may_be_plural = [
        "s", "a", "i", "x", "en", "ice", "eet", "eeth", "eese", "people",
    ];
    let is_singular = !may_be_plural.iter().any(|end| lower.ends_with(end));
    is_singular.then(|| snake(class))
}

/// 英語の単語 `word` の複数形（`Pluralizer::plural`）。
fn plural(word: &str) -> String {
    if !word.ends_with(|c: char| c.is_ascii_alphanumeric() || !c.is_ascii()) {
        return word.to_owned();
    }
    let lower = word.to_ascii_lowercase();
    if is_uncountable(&lower) {
        return word.to_owned();
    }
    let irregular = IRREGULAR.iter().find(|(singular, _)| *singular == lower);
    let plural = match irregular {
        Some((_, plural)) => (*plural).to_owned(),
        None => regular(&lower),
    };
    // 大文字と小文字は、もとの単語に合わせる。
    if word == lower {
        plural
    } else if word == word.to_uppercase() {
        plural.to_uppercase()
    } else {
        let mut characters = plural.chars();
        let first = characters.next().map(|first| first.to_ascii_uppercase());
        first.into_iter().chain(characters).collect()
    }
}

fn is_uncountable(word: &str) -> bool {
    let ends_with = |end: &str| word.strip_suffix(end).is_some_and(|rest| !rest.is_empty());
    UNCOUNTABLE.contains(&word) || ends_with("media") || ends_with("ware")
}

/// `word` は小文字。
fn regular(word: &str) -> String {
    let before = |end: &str| word.strip_suffix(end)?.chars().next_back();
    for (end, removed, added) in REGULAR {
        let matches = match *end {
            "y" => before("y").is_some_and(|c| !"aeiou".contains(c) && c != 'y'),
            "fe" => before("fe").is_some_and(|c| c != 'f'),
            end => word.ends_with(end),
        };
        if matches {
            return format!("{}{added}", &word[..word.len() - removed]);
        }
    }
    format!("{word}s")
}

/// 単語の終わり、除く文字の数、足す文字。先に合うものを使う。
const REGULAR: &[(&str, usize, &str)] = &[
    ("status", 0, "es"),
    ("quiz", 0, "zes"),
    ("mouse", 4, "ice"),
    ("louse", 4, "ice"),
    ("matrix", 2, "ices"),
    ("matrex", 2, "ices"),
    ("vertix", 2, "ices"),
    ("vertex", 2, "ices"),
    ("indix", 2, "ices"),
    ("index", 2, "ices"),
    ("x", 0, "es"),
    ("ch", 0, "es"),
    ("ss", 0, "es"),
    ("sh", 0, "es"),
    ("quy", 1, "ies"),
    ("y", 1, "ies"),
    ("hive", 0, "s"),
    ("gulf", 0, "s"),
    ("fe", 2, "ves"),
    ("lf", 1, "ves"),
    ("rf", 1, "ves"),
    ("sis", 2, "es"),
    ("tum", 2, "a"),
    ("ium", 2, "a"),
    ("taxon", 2, "a"),
    ("criterion", 2, "a"),
    ("person", 4, "ople"),
    ("man", 2, "en"),
    ("child", 0, "ren"),
    ("foot", 3, "eet"),
    ("buffalo", 0, "es"),
    ("hero", 0, "es"),
    ("potato", 0, "es"),
    ("tomato", 0, "es"),
    ("volcano", 0, "es"),
    ("alumnus", 2, "i"),
    ("bacillus", 2, "i"),
    ("cactus", 2, "i"),
    ("focus", 2, "i"),
    ("fungus", 2, "i"),
    ("nucleus", 2, "i"),
    ("radius", 2, "i"),
    ("stimulus", 2, "i"),
    ("syllabus", 2, "i"),
    ("terminus", 2, "i"),
    ("virus", 2, "i"),
    ("us", 0, "es"),
    ("alias", 0, "es"),
    ("analysis", 2, "es"),
    ("axis", 2, "es"),
    ("crisis", 2, "es"),
    ("testis", 2, "es"),
    ("thesis", 2, "es"),
    ("s", 0, ""),
];

/// 決まった複数形になる単語。
const IRREGULAR: &[(&str, &str)] = &[
    ("abuse", "abuses"),
    ("alga", "algae"),
    ("atlas", "atlases"),
    ("avalanche", "avalanches"),
    ("axis", "axes"),
    ("axe", "axes"),
    ("beef", "beefs"),
    ("blouse", "blouses"),
    ("brother", "brothers"),
    ("brownie", "brownies"),
    ("cache", "caches"),
    ("cafe", "cafes"),
    ("canvas", "canvases"),
    ("cave", "caves"),
    ("chateau", "chateaux"),
    ("child", "children"),
    ("cookie", "cookies"),
    ("corpus", "corpuses"),
    ("cow", "cows"),
    ("criterion", "criteria"),
    ("curriculum", "curricula"),
    ("curve", "curves"),
    ("demo", "demos"),
    ("die", "dice"),
    ("domino", "dominoes"),
    ("echo", "echoes"),
    ("emphasis", "emphases"),
    ("epoch", "epochs"),
    ("foe", "foes"),
    ("foot", "feet"),
    ("fungus", "fungi"),
    ("ganglion", "ganglions"),
    ("gas", "gases"),
    ("genie", "genies"),
    ("genus", "genera"),
    ("goose", "geese"),
    ("graffito", "graffiti"),
    ("grave", "graves"),
    ("hippopotamus", "hippopotami"),
    ("hoax", "hoaxes"),
    ("hoof", "hoofs"),
    ("human", "humans"),
    ("iris", "irises"),
    ("larva", "larvae"),
    ("leaf", "leaves"),
    ("lens", "lenses"),
    ("loaf", "loaves"),
    ("man", "men"),
    ("medium", "media"),
    ("memorandum", "memoranda"),
    ("money", "monies"),
    ("mongoose", "mongooses"),
    ("motto", "mottoes"),
    ("move", "moves"),
    ("mythos", "mythoi"),
    ("neurosis", "neuroses"),
    ("niche", "niches"),
    ("niveau", "niveaux"),
    ("nucleus", "nuclei"),
    ("numen", "numina"),
    ("nursery", "nurseries"),
    ("oasis", "oases"),
    ("occiput", "occiputs"),
    ("octopus", "octopuses"),
    ("opus", "opuses"),
    ("ox", "oxen"),
    ("passerby", "passersby"),
    ("penis", "penises"),
    ("person", "people"),
    ("plateau", "plateaux"),
    ("runner-up", "runners-up"),
    ("safe", "safes"),
    ("save", "saves"),
    ("sex", "sexes"),
    ("sieve", "sieves"),
    ("soliloquy", "soliloquies"),
    ("son-in-law", "sons-in-law"),
    ("stadium", "stadiums"),
    ("syllabus", "syllabi"),
    ("testis", "testes"),
    ("thief", "thieves"),
    ("tooth", "teeth"),
    ("tornado", "tornadoes"),
    ("trilby", "trilbys"),
    ("turf", "turfs"),
    ("valve", "valves"),
    ("volcano", "volcanoes"),
    ("wave", "waves"),
    ("zombie", "zombies"),
];

/// 複数形のない単語。最後の 2 つは、Laravel が足したもの。
const UNCOUNTABLE: &[&str] = &[
    "advice",
    "aircraft",
    "amoyese",
    "art",
    "audio",
    "baggage",
    "bison",
    "borghese",
    "bream",
    "breeches",
    "britches",
    "buffalo",
    "butter",
    "cantus",
    "carp",
    "cattle",
    "chassis",
    "clippers",
    "clothing",
    "coal",
    "cod",
    "coitus",
    "compensation",
    "congoese",
    "contretemps",
    "coreopsis",
    "corps",
    "cotton",
    "data",
    "debris",
    "deer",
    "diabetes",
    "djinn",
    "education",
    "eland",
    "elk",
    "emoji",
    "equipment",
    "evidence",
    "faroese",
    "feedback",
    "fish",
    "flounder",
    "flour",
    "foochowese",
    "food",
    "furniture",
    "gallows",
    "genevese",
    "genoese",
    "gilbertese",
    "gold",
    "headquarters",
    "herpes",
    "hijinks",
    "homework",
    "hottentotese",
    "impatience",
    "information",
    "innings",
    "jackanapes",
    "jeans",
    "jedi",
    "kin",
    "kiplingese",
    "knowledge",
    "kongoese",
    "leather",
    "love",
    "lucchese",
    "luggage",
    "mackerel",
    "maltese",
    "management",
    "metadata",
    "mews",
    "money",
    "moose",
    "mumps",
    "music",
    "nankingese",
    "news",
    "nexus",
    "niasese",
    "nutrition",
    "offspring",
    "oil",
    "patience",
    "pekingese",
    "piedmontese",
    "pincers",
    "pistoiese",
    "plankton",
    "pliers",
    "pokemon",
    "police",
    "polish",
    "portuguese",
    "proceedings",
    "progress",
    "rabies",
    "rain",
    "research",
    "rhinoceros",
    "rice",
    "salmon",
    "sand",
    "sarawakese",
    "scissors",
    "sea-bass",
    "series",
    "shavese",
    "shears",
    "sheep",
    "siemens",
    "silk",
    "sms",
    "soap",
    "spam",
    "species",
    "staff",
    "sugar",
    "swine",
    "talent",
    "toothpaste",
    "traffic",
    "travel",
    "trousers",
    "trout",
    "tuna",
    "us",
    "vermontese",
    "vinegar",
    "weather",
    "wenchowese",
    "wheat",
    "whiting",
    "wildebeest",
    "wood",
    "wool",
    "yengeese",
    "people",
    "trivia",
    "media",
    "recommended",
    "related",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 期待は、Laravel 13 の `Str::snake(Str::pluralStudly(...))` の結果。
    #[test]
    fn tables_are_named_after_models() {
        let names = [
            ("User", "users"),
            ("UserProfile", "user_profiles"),
            ("Category", "categories"),
            ("Day", "days"),
            ("OrderStatus", "order_statuses"),
            ("Person", "people"),
            ("UserData", "user_data"),
            ("Software", "software"),
            ("News", "news"),
            ("Shelf", "shelves"),
            ("Matrix", "matrices"),
            ("Address", "addresses"),
            ("Child", "children"),
            ("FAQ", "f_a_q_s"),
            ("Area51", "area51s"),
            ("user", "users"),
        ];
        for (class, expected) in names {
            assert_eq!(table(class), expected);
        }
    }

    #[test]
    fn pivots_keep_the_singular() {
        assert_eq!(pivot_table("RoleUser").as_deref(), Some("role_user"));
        assert_eq!(pivot_table("OrderStatus"), None);
    }
}
