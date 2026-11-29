//! Text search in many scripts: one real sentence per language, and what a search finds in it.
//!
//! For each language: words that must be found, phrases that must be found, strings that must not be found.
//! One more list says what the store cannot do, so that a change of the rules shows here and not as a surprise:
//! `limits` (a reader of the language would expect a hit, the store has none).
//!
//! The rules are in `src/tokenizer.rs` and in `Text` (`src/query.rs`). What a user can search:
//! - In a words query, a space makes two words free of each other; characters with no space between them are
//!   found together, in their order. So a run of Thai, Korean or Chinese characters as "words" is that run, and
//!   not its pieces in any place: `สิทธรรม`, `利权`, `間人`, `동하다` are in `absent` (their pieces are in the texts).
//! - Scripts with spaces (Latin, Cyrillic, Greek, Arabic, Hebrew, Hindi and the other Indic scripts): a word as it
//!   is written, in any case. Not a part of a word, not another form of it (no stems, no word without its
//!   accents or marks, no word without a joined particle such as the Arabic `ال`).
//! - Thai, Lao, Khmer, Burmese, Korean: any run of two or more characters. One character alone is found only
//!   where it stands alone.
//! - Chinese and Japanese: one word per character; a run of characters is found as that run.
//! - Tibetan: one word per syllable; the mark between syllables is not a space, so a word of two syllables is found
//!   as written. Vietnamese: one word per syllable, with spaces between them: search a word of two syllables as a
//!   phrase.
//!
//! The sentences are from the Universal Declaration of Human Rights: Article 1 (Tibetan: Article 3; Turkish: the
//! title and Article 1; German: Article 1 and Article 14 (1); the mixed prompt: Thai Article 3). The translations
//! are those that the UN human rights office (OHCHR) collects:
//! https://www.ohchr.org/en/human-rights/universal-declaration/universal-declaration-human-rights/about-universal-declaration-human-rights-translation-project
//! That page says: "If UDHR translations or materials are reproduced, users should make reference to this website
//! as a source by providing a link." They are copied here without change from the plain text files of the
//! "UDHR in XML" project, http://efele.net/udhr/d/udhr_<id>.txt, fetched 2026-11-30. `id` below is the name of
//! the file. The Thai sentence has an editor's note in square brackets; it is in the source.
//!
//! Run: `cargo test --release -p magpiedb --test languages`.

use magpiedb::*;

struct Lang {
    id: &'static str,
    text: &'static str,
    /// Found as words.
    words: &'static [&'static str],
    /// Found as a phrase.
    phrases: &'static [&'static str],
    /// In no text of this file: not found as words, not found as a phrase.
    absent: &'static [&'static str],
    /// Not found, though a reader of the language would expect it. What the store does not do.
    limits: &'static [&'static str],
}

const LANGS: &[Lang] = &[
    Lang {
        id: "tha", // Thai: no spaces between words: pairs of characters
        text: "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกันในเกียรติศักด[เกียรติศักดิ์]และสิทธิ ต่างมีเหตุผลและมโนธรรม และควรปฏิบัติต่อกันด้วยเจตนารมณ์แห่งภราดรภาพ",
        words: &["มนุษย์", "สิทธิ", "เหตุผล", "อิสระ", "ภราดรภาพ"],
        phrases: &["เกิดมามีอิสระ", "มโนธรรม และควรปฏิบัติ"],
        absent: &["ภาษาไทย", "เสรีภาพ", "กฎหมาย", "สิทธรรม"],
        limits: &["ศ"],
    },
    Lang {
        id: "lao", // Lao: no spaces between words: pairs of characters
        text: "ມະນຸດເກີດມາມີສິດເສລີພາບ ແລະ ສະເໝີໜ້າກັນໃນທາງກຽດຕິສັກ ແລະ ທາງສິດດ້ວຍມະນຸດມີສະຕິສຳປັດຊັນຍະ(ຮູ້ດີຮູ້ຊົ່ວ)ແລະມີມະໂນທຳຈື່ງຕ້ອງປະພຶດຕົນຕໍ່ກັນໃນທາງພີ່ນ້ອງ.",
        words: &["ມະນຸດ", "ເສລີພາບ", "ພີ່ນ້ອງ", "ສິດ"],
        phrases: &["ເກີດມາມີສິດເສລີພາບ ແລະ ສະເໝີໜ້າກັນ", "ຮູ້ດີຮູ້ຊົ່ວ"],
        absent: &["ພາສາລາວ", "ກົດໝາຍ"],
        limits: &["ໜ"],
    },
    Lang {
        id: "khm", // Khmer: no spaces between words: pairs of characters
        text: "មនុស្សទាំងអស់ កើតមកមានសេរីភាព និងសមភាព ក្នុងផ្នែកសេចក្ដីថ្លៃថ្នូរនិងសិទ្ធិ។ មនុស្ស មានវិចារណញ្ញាណនិងសតិសម្បជញ្ញៈជាប់ពីកំណើត ហើយគប្បីប្រព្រឹត្ដចំពោះគ្នាទៅវិញទៅមកក្នុងស្មារតីភាតរភាពជាបងប្អូន។",
        words: &["មនុស្ស", "សេរីភាព", "សិទ្ធិ", "បងប្អូន"],
        phrases: &["កើតមកមានសេរីភាព និងសមភាព", "មនុស្ស\u{200B}ទាំងអស់"],
        absent: &["ភាសាខ្មែរ", "ច្បាប់"],
        limits: &[],
    },
    Lang {
        id: "mya", // Burmese: no spaces between words: pairs of characters
        text: "လူတိုင်းသည် တူညီ လွတ်လပ်သော ဂုဏ်သိက္ခာဖြင့် လည်းကောင်း၊ တူညီလွတ်လပ်သော အခွင့်အရေးများဖြင့် လည်းကောင်း၊ မွေးဖွားလာသူများ ဖြစ်သည်။ ထိုသူတို့၌ ပိုင်းခြား ဝေဖန်တတ်သော ဉာဏ်နှင့် ကျင့်ဝတ် သိတတ်သော စိတ်တို့ရှိကြ၍ ထိုသူတို့သည် အချင်းချင်း မေတ္တာထား၍ ဆက်ဆံကျင့်သုံးသင့်၏။",
        words: &["လူတိုင်း", "လွတ်လပ်", "အခွင့်အရေး", "မေတ္တာ"],
        phrases: &["တူညီလွတ်လပ်သော အခွင့်အရေးများဖြင့်"],
        absent: &["မြန်မာစာ", "ဥပဒေ"],
        limits: &[],
    },
    Lang {
        id: "cmn_hans", // Chinese: one word per character
        text: "人人生而自由，在尊严和权利上一律平等。他们赋有理性和良心，并应以兄弟关系的精神相对待。",
        words: &["尊严", "权利", "兄弟", "们"],
        phrases: &["生而自由", "理性和良心"],
        absent: &["法律", "东京", "利权"],
        limits: &["權利"],
    },
    Lang {
        id: "jpn", // Japanese: one word per character
        text: "すべての人間は、生まれながらにして自由であり、かつ、尊厳と権利とについて平等である。人間は、理性と良心とを授けられており、互いに同胞の精神をもって行動しなければならない。",
        words: &["人間", "権利", "同胞", "すべて"],
        phrases: &["尊厳と権利", "生まれながらにして自由"],
        absent: &["東京", "法律", "間人"],
        limits: &["スベテ"],
    },
    Lang {
        id: "kor", // Korean: a noun and its particle are one written word: pairs of syllables
        text: "모든 인간은 태어날 때부터 자유로우며 그 존엄과 권리에 있어 동등하다. 인간은 천부적으로 이성과 양심을 부여받았으며 서로 형제애의 정신으로 행동하여야 한다.",
        words: &["인간", "권리", "형제애", "모든", "그"],
        phrases: &["존엄과 권리", "인간은 천부적으로"],
        absent: &["한국어", "자유는", "법률", "동하다"],
        limits: &["때"],
    },
    Lang {
        id: "arb", // Arabic: words between spaces, as written
        text: "يولد جميع الناس أحرارًا متساوين في الكرامة والحقوق. وقد وهبوا عقلاً وضميرًا وعليهم أن يعامل بعضهم بعضًا بروح الإخاء.",
        words: &["الناس", "الكرامة", "جميع", "أحرارًا"],
        phrases: &["جميع الناس", "في الكرامة والحقوق"],
        absent: &["السلام", "القانون"],
        limits: &["ناس", "الحقوق", "أحرارا"],
    },
    Lang {
        id: "heb", // Hebrew: words between spaces, as written
        text: "כל בני אדם נולדו בני חורין ושווים בערכם ובזכויותיהם. כולם חוננו בתבונה ובמצפון, לפיכך חובה עליהם לנהוג איש ברעהו ברוח של אחוה.",
        words: &["אדם", "חורין", "כולם", "אחוה"],
        phrases: &["בני חורין", "כל בני אדם נולדו"],
        absent: &["שלום", "חוק"],
        limits: &["תבונה", "שווים"],
    },
    Lang {
        id: "hin", // Hindi: words between spaces; the marks inside a word stay in it
        text: "सभी मनुष्यों को गौरव और अधिकारों के मामले में जन्मजात स्वतन्त्रता और समानता प्राप्त है । उन्हें बुद्धि और अन्तरात्मा की देन प्राप्त है और परस्पर उन्हें भाईचारे के भाव से बर्ताव करना चाहिए ।",
        words: &["मनुष्यों", "स्वतन्त्रता", "बुद्धि", "अधिकारों", "भाईचारे"],
        phrases: &["जन्मजात स्वतन्त्रता और समानता", "गौरव और अधिकारों"],
        absent: &["हिन्दी", "कानून", "मनुष", "स्वतन", "बुद", "धि"],
        limits: &["मनुष्य", "स्वतंत्रता"],
    },
    Lang {
        id: "rus", // Russian: words between spaces, any case
        text: "Все люди рождаются свободными и равными в своем достоинстве и правах. Они наделены разумом и совестью и должны поступать в отношении друг друга в духе братства.",
        words: &["люди", "ЛЮДИ", "братства", "Достоинстве"],
        phrases: &["друг друга", "ВСЕ ЛЮДИ рождаются"],
        absent: &["свобода", "закон"],
        limits: &["право", "своём"],
    },
    Lang {
        id: "ell_monotonic", // Greek: words between spaces, any case; one sigma
        text: "Όλοι οι άνθρωποι γεννιούνται ελεύθεροι και ίσοι στην αξιοπρέπεια και τα δικαιώματα. Είναι προικισμένοι με λογική και συνείδηση, και οφείλουν να συμπεριφέρονται μεταξύ τους με πνεύμα αδελφοσύνης.",
        words: &["άνθρωποι", "ΆΝΘΡΩΠΟΙ", "αδελφοσύνης", "ΑΔΕΛΦΟΣΎΝΗΣ", "ΤΟΥΣ", "όλοι"],
        phrases: &["μεταξύ τους", "ΜΕΤΑΞΎ ΤΟΥΣ", "ελεύθεροι και ίσοι"],
        absent: &["ελευθερία", "νόμος"],
        limits: &["ΑΝΘΡΩΠΟΙ", "ανθρωποι"],
    },
    Lang {
        id: "tur", // Turkish: words between spaces; i and İ are one letter, ı is another
        text: "İnsan hakları evrensel beyannamesi. Bütün insanlar hür, haysiyet ve haklar bakımından eşit doğarlar. Akıl ve vicdana sahiptirler ve birbirlerine karşı kardeşlik zihniyeti ile hareket etmelidirler.",
        words: &["insan", "İNSAN", "akıl", "BÜTÜN", "kardeşlik", "KARDEŞLİK", "ZİHNİYETİ"],
        phrases: &["insan hakları", "eşit doğarlar", "KARDEŞLİK ZİHNİYETİ İLE"],
        absent: &["ınsan", "akil", "hukuk"],
        limits: &["AKIL", "HAKLARI", "BAKIMINDAN"],
    },
    Lang {
        id: "deu_1996", // German: words between spaces; ß is ss
        text: "Alle Menschen sind frei und gleich an Würde und Rechten geboren. Sie sind mit Vernunft und Gewissen begabt und sollen einander im Geist der Brüderlichkeit begegnen. Jeder hat das Recht, in anderen Ländern vor Verfolgung Asyl zu suchen und zu genießen.",
        words: &["würde", "WÜRDE", "Brüderlichkeit", "genießen", "geniessen", "GENIESSEN", "ländern"],
        phrases: &["Geist der Brüderlichkeit", "zu suchen und zu geniessen"],
        absent: &["wurde", "Bruder", "Gesetz", "genie"],
        limits: &["wuerde", "Laendern", "Rechte"],
    },
    Lang {
        id: "bod", // Tibetan: a mark between syllables: one word per syllable
        text: "སྐྱེ་བོ་རེ་རེར་སྲོག་འཚོ་བ་དང༌། རང་དབང་ལ་སྤྱོད་པ། ལུས་པོ་བདེ་སྐུང་བཅས་ཀྱི་ཐོབ་ཐང་ཡོད༎",
        words: &["ཐོབ་ཐང", "རང་དབང", "སྲོག"],
        phrases: &["ཐོབ་ཐང་ཡོད", "རང་དབང་ལ་སྤྱོད་པ"],
        absent: &["བོད་ཡིག", "ཁྲིམས", "སྐྱ", "དབང་རང"],
        limits: &[],
    },
    Lang {
        id: "vie", // Vietnamese: the source text has each tone mark as a character of its own
        text: "Tâ\u{0301}t ca\u{0309} mo\u{0323}i ngươ\u{0300}i sinh ra đê\u{0300}u đươ\u{0323}c tư\u{0323} do va\u{0300} bi\u{0300}nh đă\u{0309}ng vê\u{0300} nhân phâ\u{0309}m va\u{0300} quyê\u{0300}n. Mo\u{0323}i con ngươ\u{0300}i đê\u{0300}u đươ\u{0323}c ta\u{0323}o hoa\u{0301} ban cho ly\u{0301} tri\u{0301} va\u{0300} lương tâm va\u{0300} câ\u{0300}n pha\u{0309}i đô\u{0301}i xư\u{0309} vơ\u{0301}i nhau trong ti\u{0300}nh bă\u{0300}ng hư\u{0303}u.",
        words: &["ngươ\u{0300}i", "quyê\u{0300}n", "bi\u{0300}nh đă\u{0309}ng", "sinh"],
        phrases: &["tư\u{0323} do va\u{0300} bi\u{0300}nh đă\u{0309}ng", "ly\u{0301} tri\u{0301} va\u{0300} lương tâm"],
        absent: &["nguoi", "ngươ", "quyê", "luật"],
        limits: &["người", "ngu\u{031B}o\u{031B}\u{0300}i"],
    },
];

struct TempDir(std::path::PathBuf);
impl TempDir {
    fn new(tag: &str) -> TempDir {
        let d = std::env::temp_dir().join(format!("magpie-languages-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        TempDir(d)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A store with one span per text. The span id is the text's id.
fn store(tag: &str, texts: &[(&str, &str)]) -> (TempDir, Store) {
    let dir = TempDir::new(tag);
    let st = Store::open(&dir.0, Options::default()).unwrap();
    let spans = texts.iter().enumerate().map(|(i, (id, text))| {
        let mut s = Span::new(format!("trace-{id}"), *id, "model_generation", i as i64);
        // the same text finds its span from the input and from the output
        if i % 2 == 0 { s.input = text.to_string() } else { s.output = text.to_string() }
        s
    });
    st.write(spans).unwrap();
    st.commit().unwrap();
    (dir, st)
}

/// The ids of the spans that a text query finds, sorted.
fn hits(st: &Store, text: Text) -> Vec<String> {
    let found = st.search(&Filter { text: Some(text), ..Default::default() }, Sort::Oldest, 100).unwrap();
    let mut ids: Vec<String> = found.into_iter().map(|h| h.span_id).collect();
    ids.sort();
    ids
}

#[test]
fn every_language() {
    let texts: Vec<(&str, &str)> = LANGS.iter().map(|l| (l.id, l.text)).collect();
    let (_dir, st) = store("all", &texts);
    assert_eq!(st.span_count(), LANGS.len() as u64);
    assert!(LANGS.len() >= 14);
    let none: [&str; 0] = [];
    for l in LANGS {
        assert!(!l.words.is_empty() && !l.phrases.is_empty() && !l.absent.is_empty(), "{}: a word, a phrase and an absent string", l.id);
        for q in l.words {
            assert_eq!(hits(&st, Text::words(*q)), [l.id], "{}: words {q:?}", l.id);
        }
        for q in l.phrases {
            assert_eq!(hits(&st, Text::phrase(*q)), [l.id], "{}: phrase {q:?}", l.id);
        }
        for q in l.absent.iter().chain(l.limits) {
            assert_eq!(hits(&st, Text::words(*q)), none, "{}: words {q:?} must not be found", l.id);
            assert_eq!(hits(&st, Text::phrase(*q)), none, "{}: phrase {q:?} must not be found", l.id);
        }
    }
    // Chinese and Japanese share Han characters: a word of both languages finds both sentences
    assert_eq!(hits(&st, Text::words("自由")), ["cmn_hans", "jpn"]);
    assert_eq!(hits(&st, Text::phrase("自由")), ["cmn_hans", "jpn"]);
    // the Vietnamese sentence must still be in the form of its source: the tone marks are characters of their own
    let vie = LANGS.iter().find(|l| l.id == "vie").unwrap().text;
    assert!(vie.contains("Tâ\u{0301}t") && !vie.contains("Tất"), "an editor changed the Vietnamese text to NFC");
}

/// A prompt as an agent sends it: JSON text with English, Thai, a JSON escape (`\n` as two characters) and an emoji.
/// A words query: a space makes two words free of each other; characters with no space between them are found
/// together, in their order (`Text` in `src/query.rs`). The second text of each pair has the same pieces in other
/// places: with "every piece is somewhere in the text" it would be a hit.
#[test]
fn no_space_means_together() {
    let (_dir, st) = store(
        "together",
        &[
            ("mail", "send an e-mail to user@example.com about order 123e4567-e89b"),
            ("mail-pieces", "mail e; example user com; e89b 123e4567"),
            ("han", "错误: 内存不足"),
            ("han-pieces", "足不存内"),
            ("thai", "สิทธิ และ ธรรม"),
            ("korean", "한국어를 배운다"),
            ("korean-pieces", "어를 국어 한국"),
            ("json", r#"{"content":"see\nRefund-policy, v2"}"#),
        ],
    );
    let none: [&str; 0] = [];
    let words = |q: &str| hits(&st, Text::words(q));
    // Latin: a sign between two words and no space
    assert_eq!(words("e-mail"), ["mail"]);
    assert_eq!(words("E-Mail"), ["mail"]);
    assert_eq!(words("mail e"), ["mail", "mail-pieces"]); // with a space: free, in any order
    assert_eq!(words("user@example.com"), ["mail"]);
    assert_eq!(words("123e4567-e89b"), ["mail"]);
    assert_eq!(words("e89b-123e4567"), ["mail-pieces"]); // the order of the other text
    assert_eq!(words("com@user"), none); // in no text in this order
    assert_eq!(words("e89b 123e4567 user"), ["mail", "mail-pieces"]);
    assert_eq!(words("user@example.com e-mail order"), ["mail"]); // three parts, in any order
    // Chinese: a run is that run
    assert_eq!(words("内存不足"), ["han"]);
    assert_eq!(words("不足 内存"), ["han"]); // two runs, in any order
    assert_eq!(words("足不"), ["han-pieces"]);
    assert_eq!(words("足 不 存 内"), ["han", "han-pieces"]);
    // Thai: `สิทธรรม` has only pairs that are in the text (`สิทธิ`, `ธรรม`), but the text does not have that run
    assert_eq!(words("สิทธรรม"), none);
    assert_eq!(words("ธรรม สิทธิ"), ["thai"]);
    // Korean
    assert_eq!(words("한국어"), ["korean"]);
    assert_eq!(words("국어 한국"), ["korean", "korean-pieces"]);
    // a word after a JSON escape is found without the escape letter, also as a piece of a part
    assert_eq!(words("refund-policy"), ["json"]);
    assert_eq!(words("policy-refund"), none);
    // a part with no word in it is left out; a text with no word at all is refused
    assert_eq!(words("-- e-mail !!"), ["mail"]);
    assert!(matches!(st.search(&Filter { text: Some(Text::words("-- !!")), ..Default::default() }, Sort::Oldest, 10), Err(Error::InvalidQuery(_))));
    // a phrase query does not change: its spaces are part of the phrase
    assert_eq!(hits(&st, Text::phrase("e mail to user")), ["mail"]);
    assert_eq!(hits(&st, Text::phrase("mail e")), ["mail-pieces"]);
}

#[test]
fn mixed_prompt() {
    let prompt = r#"{"role":"user","content":"Translate to English:\nคนทุกคนมีสิทธิในการดำรงชีวิต เสรีภาพ และความมั่นคงแห่งตัวตน 🙏\nReply as JSON."}"#;
    assert!(prompt.contains(r"\nReply"));
    let article_1 = "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกันในเกียรติศักด[เกียรติศักดิ์]และสิทธิ ต่างมีเหตุผลและมโนธรรม และควรปฏิบัติต่อกันด้วยเจตนารมณ์แห่งภราดรภาพ";
    let (_dir, st) = store("mixed", &[("prompt", prompt), ("article-1", article_1)]);
    let none: [&str; 0] = [];
    // words: English, Thai, both; the word after the JSON escape
    assert_eq!(hits(&st, Text::words("translate")), ["prompt"]);
    assert_eq!(hits(&st, Text::words("เสรีภาพ")), ["prompt"]); // between two spaces in the text
    assert_eq!(hits(&st, Text::words("ดำรงชีวิต")), ["prompt"]); // inside a run
    assert_eq!(hits(&st, Text::words("reply")), ["prompt"]);
    assert_eq!(hits(&st, Text::words("JSON เสรีภาพ Translate")), ["prompt"]);
    assert_eq!(hits(&st, Text::words("สิทธิ")), ["article-1", "prompt"]);
    // phrases: in Thai over a space, over the emoji and the escape, in English
    assert_eq!(hits(&st, Text::phrase("ดำรงชีวิต เสรีภาพ")), ["prompt"]);
    assert_eq!(hits(&st, Text::phrase("แห่งตัวตน reply as json")), ["prompt"]);
    assert_eq!(hits(&st, Text::phrase("translate to english")), ["prompt"]);
    // not found
    assert_eq!(hits(&st, Text::words("ภาษาไทย")), none);
    assert_eq!(hits(&st, Text::words("translate เสมอภาค")), none); // one word from each text
    assert_eq!(hits(&st, Text::phrase("เสรีภาพ ดำรงชีวิต")), none); // the other order
    assert_eq!(hits(&st, Text::phrase("english reply")), none);
    // Limit: the `n` of an escape before a Thai (or Chinese) character is a word of its own, so a phrase does
    // not go over that line break. Before a Latin word it does (`\nReply` above).
    assert_eq!(hits(&st, Text::phrase("to english คนทุกคน")), none);
    assert_eq!(hits(&st, Text::phrase("english n คนทุกคน")), ["prompt"]);
    // an emoji is not a word
    let emoji = st.search(&Filter { text: Some(Text::words("🙏")), ..Default::default() }, Sort::Oldest, 10);
    assert!(matches!(emoji, Err(Error::InvalidQuery(_))), "{emoji:?}");
}

/// Marks, the two Unicode normal forms, the zero width space. The texts of this test were written for it.
#[test]
fn marks_and_normal_forms() {
    let (_dir, st) = store("forms", &[
        ("nfc", "Café Zoë"),                       // é and ë as one character each (NFC, the usual form)
        ("nfd", "Cafe\u{301} Zoe\u{308}"),         // e and the accent as two characters (NFD: macOS file names)
        ("khm-spaces", "ខ្ញុំ\u{200B}ស្រឡាញ់\u{200B}ភាសា\u{200B}ខ្មែរ"), // "I love the Khmer language", a zero width space between the words
        ("khm", "ខ្ញុំស្រឡាញ់ភាសាខ្មែរ"),                 // the same without
        ("keycap", "1\u{FE0F}\u{20E3} first \u{2764}\u{FE0F} then"), // digit one as a keycap emoji, a red heart
        ("hin", "हिन्दी"),
    ]);
    let none: [&str; 0] = [];
    // Limit: a word is found in the form it is written in. NFC text and NFD text do not find each other.
    assert_eq!(hits(&st, Text::words("café")), ["nfc"]);
    assert_eq!(hits(&st, Text::words("cafe\u{301}")), ["nfd"]);
    assert_eq!(hits(&st, Text::phrase("CAFE\u{301} ZOE\u{308}")), ["nfd"]);
    // the accent is in the word: the letters before it are not a word (they were, when a mark ended a word)
    assert_eq!(hits(&st, Text::words("cafe")), none);
    assert_eq!(hits(&st, Text::words("zoe")), none);
    assert_eq!(hits(&st, Text::words("हिन")), none);
    assert_eq!(hits(&st, Text::words("हिन्दी")), ["hin"]);
    // a zero width space in the text or in the query changes nothing
    for q in ["ស្រឡាញ់ភាសាខ្មែរ", "ស្រឡាញ់\u{200B}ភាសាខ្មែរ", "ស្រឡាញ់\u{200B}ភាសា\u{200B}ខ្មែរ"] {
        assert_eq!(hits(&st, Text::phrase(q)), ["khm", "khm-spaces"], "{q:?}");
        assert_eq!(hits(&st, Text::words(q)), ["khm", "khm-spaces"], "{q:?}");
    }
    // the marks of an emoji are not part of a word: the digit and the words around the heart are found
    assert_eq!(hits(&st, Text::words("1")), ["keycap"]);
    assert_eq!(hits(&st, Text::phrase("1 first then")), ["keycap"]);
}

/// What the text of a file costs in the index. Not a test: it prints counts and bytes, no times.
/// `LANG_TEXT=<file, one text per line> cargo test --release -p magpiedb --test languages size_on_text -- --ignored --nocapture`
/// One span per line (the text is its input), one commit, close (waits for the merges), then the size of every
/// kind of file in the store folder. `.term` is the list of words, `.idx` says which spans have a word, `.pos`
/// where in the span, `.store` is the text itself.
#[test]
#[ignore]
fn size_on_text() {
    let path = std::env::var("LANG_TEXT").expect("LANG_TEXT=<file, one text per line>");
    let text = std::fs::read_to_string(&path).unwrap();
    let dir = TempDir::new("size");
    let st = Store::open(&dir.0, Options::default()).unwrap();
    let (mut spans, mut bytes) = (0u64, 0u64);
    let mut batch = Vec::new();
    let start = std::time::Instant::now(); // a time only on a quiet machine (AGENTS rule 2)
    for line in text.lines().filter(|l| !l.is_empty()) {
        let mut s = Span::new(format!("t{spans}"), "s", "model_generation", spans as i64);
        s.input = line.to_string();
        (spans, bytes) = (spans + 1, bytes + line.len() as u64);
        batch.push(s);
        if batch.len() == 1000 {
            st.write(std::mem::take(&mut batch)).unwrap();
        }
    }
    st.write(batch).unwrap();
    st.commit().unwrap();
    let load_seconds = start.elapsed().as_secs_f64();
    assert_eq!(st.span_count(), spans);
    let segments = st.segments().unwrap().len();
    st.close().unwrap();
    // bytes per file extension, the span index (the store folder) and the trace index (traces/) apart
    let mut sizes = std::collections::BTreeMap::<String, u64>::new();
    for (folder, tag) in [(dir.0.clone(), "spans"), (dir.0.join("traces"), "traces")] {
        for e in std::fs::read_dir(folder).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_file() {
                let ext = e.path().extension().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
                *sizes.entry(format!("{tag}.{ext}")).or_default() += e.metadata().unwrap().len();
            }
        }
    }
    let total: u64 = sizes.values().sum();
    let parts: Vec<String> = sizes.iter().map(|(k, v)| format!("\"{k}\": {v}")).collect();
    println!(
        "{{\"file\": {:?}, \"spans\": {spans}, \"text_bytes\": {bytes}, \"load_seconds\": {load_seconds:.3}, \"store_bytes\": {total}, \"segments\": {segments}, \"bytes_by_file_kind\": {{{}}}}}",
        std::path::Path::new(&path).file_name().unwrap(),
        parts.join(", ")
    );
}
