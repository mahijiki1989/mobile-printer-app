//! Unicode Devanagari (Hindi) -> legacy "Kruti Dev 010" font encoding.
//!
//! Kruti Dev 010 is a non-Unicode font: it re-draws ordinary Windows-1252
//! (ASCII / Latin-1) code points as Devanagari glyphs. To make text appear in
//! Devanagari when the target document uses Kruti Dev 010 we must emit those
//! code points instead of real Unicode Devanagari.
//!
//! The conversion follows the well-known ordered replacement table of the
//! classic JavaScript "Unicode to Krutidev" converter used by most Hindi typing
//! web sites, with a few corrections (listed below). It runs in four stages:
//!
//! 1. Normalisation (one pass over chars): precomposed nukta letters are
//!    decomposed, ZWJ is dropped, an explicit halant (halant not followed by a
//!    consonant) is tagged with ZWNJ, ASCII / Unicode punctuation is mapped to
//!    the Kruti Dev codes that draw that punctuation, Devanagari digits are
//!    mapped to digits.
//! 2. Reph: "र्" + consonant cluster + vowel signs  ->  cluster + signs + "Z".
//! 3. Short-i: consonant cluster + "ि"  ->  "f" + cluster.
//! 4. The ordered replacement table (order matters, longer / special forms
//!    first, exactly like the JS converter).
//!
//! Cost: roughly `TABLE.len()` substring scans (about 150) over the text plus
//! one allocation per table entry that actually occurs. For a few hundred
//! characters this is a few tens of microseconds, fine for live updates.
//!
//! Confidence notes
//! ----------------
//! Sure (match the classic converter and Kruti Dev typing charts): all plain
//! consonants, half forms, vowels, matras, "f"/"Z" reordering, क्ष {k, त्र =,
//! ज्ञ K, श्र J, द्ध ), द्य |, द्व }, द्द í, त्त Ùk, ट्ट ê, ट्ठ ë, ड्ड ì, ड्ढ ï,
//! ह्न à, ह्य á, ह्म ã, क्र Ø, फ्र Ý, द्र æ, ट्र Vª, रु #, रू :, कृ —, दृ –,
//! ड़ M+, ढ़ <+, । A, comma ], full stop -, ? \, ( ¼, ) ½, - &, = ¾.
//!
//! Best guesses / deliberate deviations:
//! * Devanagari digits: emitted as ASCII 0-9 (requested). The classic
//!   converter instead emits the font's Devanagari-digit glyphs
//!   (०१२३४५६७८९ -> å ƒ „ … † ‡ ˆ ‰ Š ‹); flip `DEVANAGARI_DIGIT_GLYPHS`.
//! * प्र -> "iz" (requested; what typists type). The classic table uses the
//!   single ligature glyph "ç".
//! * Nukta letters क़ ख़ ग़ ज़ फ़ (and य़ ऩ ऱ ऴ) get the Kruti nukta "+" appended
//!   (d+ [k+ x+ t+ Q+ ...); the classic converter silently drops those nuktas.
//! * ॐ -> "¬", ऽ -> "·", ॅ -> "W", ॉ -> "‚" (U+201A), ऑ -> "v‚", ँ -> "¡",
//!   ः -> "%", ॰ -> "Œ", ह्र -> "ºz", छ्य/ट्य/ठ्य/ड्य/ढ्य -> "Nî/Vî/Bî/Mî/<î",
//!   ड्र/ढ्र/छ्र -> "Mª/<ª/Nª", त्र् -> "«", क्ष् -> "{", ह्/हृ -> "º"/"â":
//!   taken from the classic table, not independently verified.
//! * Reph + anusvara: "Z" is placed after ं/ँ (classic behaviour, e.g.
//!   "o"kksaZ"); the font also has a combined glyph "±" that is not used.
//! * The reph is moved over the whole consonant cluster (मर्त्य -> eR;Z); the
//!   classic converter only skips one consonant and breaks such clusters.
//! * ASCII punctuation with no confirmed glyph: "/" -> "@", "+" -> "$",
//!   ":" -> "%" (visarga, looks like a colon), straight quotes ' and " -> the
//!   curly-quote codes (^ * Þ ß). "!" is kept ("!" draws "!"). Other ASCII
//!   symbols (; < > [ ] | \ ~ ` _ & # % * ^ @ $) are left unchanged although
//!   the font draws them as Devanagari; no reliable glyph is known.
//! * Latin letters are left unchanged (they will render as Devanagari glyphs
//!   in Kruti Dev; nothing better is possible in this font).

const HALANT: char = '\u{094D}';
const NUKTA: char = '\u{093C}';
const I_MATRA: char = '\u{093F}';
const RA: char = '\u{0930}';
const ZWJ: char = '\u{200D}';
const ZWNJ: char = '\u{200C}';

/// false: ०..९ -> ASCII 0..9. true: the Kruti Dev Devanagari digit glyphs.
const DEVANAGARI_DIGIT_GLYPHS: bool = false;
const DIGIT_GLYPHS: [char; 10] = ['å', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹'];

#[inline]
fn is_consonant(c: char) -> bool {
    ('\u{0915}'..='\u{0939}').contains(&c)
}

/// Signs the reph "Z" is placed after (classic set, plus ॉ).
#[inline]
fn is_reph_trailing_sign(c: char) -> bool {
    matches!(
        c,
        'ा' | 'ि' | 'ी' | 'ु' | 'ू' | 'ृ' | 'े' | 'ै' | 'ो' | 'ौ' | 'ॉ' | 'ॅ' | 'ं' | 'ँ'
    )
}

/// Index just past the consonant cluster starting at `i` (which must be a
/// consonant): C [nukta] (halant C [nukta])*
fn cluster_end(c: &[char], mut i: usize) -> usize {
    i += 1;
    if c.get(i) == Some(&NUKTA) {
        i += 1;
    }
    while c.get(i) == Some(&HALANT) && c.get(i + 1).map_or(false, |&x| is_consonant(x)) {
        i += 2;
        if c.get(i) == Some(&NUKTA) {
            i += 1;
        }
    }
    i
}

/// Ordered replacement table. Sources are in normalised (decomposed-nukta)
/// form. Order is significant.
static TABLE: &[(&str, &str)] = &[
    // explicit halant (tagged with ZWNJ during normalisation)
    ("\u{094D}\u{200C}", "~"),
    // nukta letters, half forms first
    ("\u{092B}\u{093C}\u{094D}", "¶+"), // फ़्
    ("\u{0915}\u{093C}\u{094D}", "D+"), // क़्
    ("\u{0916}\u{093C}\u{094D}", "[+"), // ख़्
    ("\u{0917}\u{093C}\u{094D}", "X+"), // ग़्
    ("\u{091C}\u{093C}\u{094D}", "T+"), // ज़्
    ("\u{0915}\u{093C}", "d+"),         // क़
    ("\u{0916}\u{093C}", "[k+"),        // ख़
    ("\u{0917}\u{093C}", "x+"),         // ग़
    ("\u{091C}\u{093C}", "t+"),         // ज़
    ("\u{0921}\u{093C}", "M+"),         // ड़
    ("\u{0922}\u{093C}", "<+"),         // ढ़
    ("\u{092B}\u{093C}", "Q+"),         // फ़
    // special conjuncts
    ("त्त्", "Ù"),
    ("त्त", "Ùk"),
    ("क्त", "Dr"),
    ("दृ", "–"),
    ("कृ", "—"),
    ("ह्न", "à"),
    ("ह्य", "á"),
    ("हृ", "â"),
    ("ह्म", "ã"),
    ("ह्र", "ºz"),
    ("ह्", "º"),
    ("द्द", "í"),
    ("क्ष्", "{"),
    ("क्ष", "{k"),
    ("त्र्", "«"),
    ("त्र", "="),
    ("ज्ञ", "K"),
    ("छ्य", "Nî"),
    ("ट्य", "Vî"),
    ("ठ्य", "Bî"),
    ("ड्य", "Mî"),
    ("ढ्य", "<î"),
    ("द्य", "|"),
    ("द्व", "}"),
    ("श्र", "J"),
    ("ट्र", "Vª"),
    ("ड्र", "Mª"),
    ("ढ्र", "<ª"),
    ("छ्र", "Nª"),
    ("क्र", "Ø"),
    ("फ्र", "Ý"),
    ("द्र", "æ"),
    // generic "्र" before रु/रू so that e.g. प्रु is not broken into प् + रु
    ("्र", "z"),
    ("रु", "#"),
    ("रू", ":"),
    // independent vowels
    ("ऑ", "v‚"),
    ("ओ", "vks"),
    ("औ", "vkS"),
    ("आ", "vk"),
    ("अ", "v"),
    ("ई", "bZ"),
    ("इ", "b"),
    ("उ", "m"),
    ("ऊ", "Å"),
    ("ऐ", ",s"),
    ("ए", ","),
    ("ऋ", "_"),
    // consonants (half form first)
    ("क्", "D"),
    ("क", "d"),
    ("ख्", "["),
    ("ख", "[k"),
    ("ग्", "X"),
    ("ग", "x"),
    ("घ्", "?"),
    ("घ", "?k"),
    ("ङ", "³"),
    ("च्", "P"),
    ("च", "p"),
    ("छ", "N"),
    ("ज्", "T"),
    ("ज", "t"),
    ("झ्", "÷"),
    ("झ", ">"),
    ("ञ", "¥"),
    ("ट्ट", "ê"),
    ("ट्ठ", "ë"),
    ("ट", "V"),
    ("ठ", "B"),
    ("ड्ड", "ì"),
    ("ड्ढ", "ï"),
    ("ड", "M"),
    ("ढ", "<"),
    ("ण्", "."),
    ("ण", ".k"),
    ("त्", "R"),
    ("त", "r"),
    ("थ्", "F"),
    ("थ", "Fk"),
    ("द्ध", ")"),
    ("द", "n"),
    ("ध्", "/"),
    ("ध", "/k"),
    ("न्", "U"),
    ("न", "u"),
    ("प्", "I"),
    ("प", "i"),
    ("फ्", "¶"),
    ("फ", "Q"),
    ("ब्", "C"),
    ("ब", "c"),
    ("भ्", "H"),
    ("भ", "Hk"),
    ("म्", "E"),
    ("म", "e"),
    ("य्", "¸"),
    ("य", ";"),
    ("र", "j"),
    ("ल्", "Y"),
    ("ल", "y"),
    ("ळ", "G"),
    ("व्", "O"),
    ("व", "o"),
    ("श्", "'"),
    ("श", "'k"),
    ("ष्", "\""),
    ("ष", "\"k"),
    ("स्", "L"),
    ("स", "l"),
    ("ह", "g"),
    // vowel signs and other marks
    ("ॉ", "‚"),
    ("ो", "ks"),
    ("ौ", "kS"),
    ("ा", "k"),
    ("ी", "h"),
    ("ु", "q"),
    ("ू", "w"),
    ("ृ", "`"),
    ("े", "s"),
    ("ै", "S"),
    ("ं", "a"),
    ("ँ", "¡"),
    ("ः", "%"),
    ("ॅ", "W"),
    ("ऽ", "·"),
    ("ॐ", "¬"),
    ("्", "~"),
    ("\u{093C}", "+"),
    ("\u{200C}", ""),
];

/// Stage 1: normalisation + punctuation/digit mapping.
fn normalise(s: &str) -> Vec<char> {
    let src: Vec<char> = s.chars().filter(|&c| c != ZWJ).collect();
    let mut out = Vec::with_capacity(src.len() + 8);
    let mut dquote_open = true;
    for (i, &c) in src.iter().enumerate() {
        match c {
            // precomposed nukta letters -> base + nukta
            '\u{0929}' => out.extend(['न', NUKTA]),
            '\u{0931}' => out.extend(['र', NUKTA]),
            '\u{0934}' => out.extend(['ळ', NUKTA]),
            '\u{0958}' => out.extend(['क', NUKTA]),
            '\u{0959}' => out.extend(['ख', NUKTA]),
            '\u{095A}' => out.extend(['ग', NUKTA]),
            '\u{095B}' => out.extend(['ज', NUKTA]),
            '\u{095C}' => out.extend(['ड', NUKTA]),
            '\u{095D}' => out.extend(['ढ', NUKTA]),
            '\u{095E}' => out.extend(['फ', NUKTA]),
            '\u{095F}' => out.extend(['य', NUKTA]),
            HALANT => {
                out.push(HALANT);
                let next_is_cons = src.get(i + 1).map_or(false, |&n| is_consonant(n) || n == ZWNJ);
                if !next_is_cons {
                    out.push(ZWNJ); // explicit (visible) halant
                }
            }
            '०'..='९' => {
                let d = c as u32 - '०' as u32;
                out.push(if DEVANAGARI_DIGIT_GLYPHS {
                    DIGIT_GLYPHS[d as usize]
                } else {
                    char::from(b'0' + d as u8)
                });
            }
            '।' => out.push('A'),
            '॥' => out.extend(['A', 'A']),
            '॰' => out.push('Œ'),
            ',' => out.push(']'),
            '.' => out.push('-'),
            '-' => out.push('&'),
            '?' => out.push('\\'),
            '(' => out.push('¼'),
            ')' => out.push('½'),
            '{' => out.push('¿'),
            '}' => out.push('À'),
            '=' => out.push('¾'),
            '‘' => out.push('^'),
            '’' => out.push('*'),
            '“' => out.push('Þ'),
            '”' => out.push('ß'),
            // best guesses
            '/' => out.push('@'),
            '+' => out.push('$'),
            ':' => out.push('%'),
            '\'' => {
                let after_word = i > 0 && !src[i - 1].is_whitespace();
                out.push(if after_word { '*' } else { '^' });
            }
            '"' => {
                out.push(if dquote_open { 'Þ' } else { 'ß' });
                dquote_open = !dquote_open;
            }
            _ => out.push(c),
        }
    }
    out
}

/// Stage 2: move reph after its syllable, marking it with 'Z'.
fn move_reph(c: &[char]) -> Vec<char> {
    let n = c.len();
    let mut out = Vec::with_capacity(n + 4);
    let mut i = 0;
    while i < n {
        if c[i] == RA
            && c.get(i + 1) == Some(&HALANT)
            && c.get(i + 2).map_or(false, |&x| is_consonant(x))
        {
            let start = i + 2;
            let mut j = cluster_end(c, start);
            while j < n && is_reph_trailing_sign(c[j]) {
                j += 1;
            }
            out.extend_from_slice(&c[start..j]);
            out.push('Z');
            i = j;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// Stage 3: put the short-i matra ('f') before its consonant cluster.
fn move_short_i(c: &[char]) -> String {
    let mut out: Vec<char> = Vec::with_capacity(c.len());
    for &ch in c {
        if ch != I_MATRA {
            out.push(ch);
            continue;
        }
        let k = out.len();
        let mut pos = k;
        if k > 0 {
            let mut s = k - 1;
            if out[s] == NUKTA && s > 0 {
                s -= 1;
            }
            if is_consonant(out[s]) {
                // walk left over preceding half consonants "C्"
                while s >= 2 && out[s - 1] == HALANT {
                    let mut t = s - 2;
                    if out[t] == NUKTA && t > 0 {
                        t -= 1;
                    }
                    if is_consonant(out[t]) {
                        s = t;
                    } else {
                        break;
                    }
                }
                pos = s;
            }
        }
        out.insert(pos, 'f');
    }
    out.into_iter().collect()
}

/// Convert Unicode Devanagari text to Kruti Dev 010 encoding.
pub fn to_krutidev(s: &str) -> String {
    if s.is_ascii() && !s.bytes().any(|b| b"',.-?(){}=/+:\"".contains(&b)) {
        return s.to_owned();
    }
    let chars = normalise(s);
    let chars = move_reph(&chars);
    let mut text = move_short_i(&chars);
    for &(from, to) in TABLE {
        if text.contains(from) {
            text = text.replace(from, to);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::to_krutidev;

    macro_rules! kt {
        ($($name:ident: $input:expr => $expected:expr;)*) => {
            $(
                #[test]
                fn $name() {
                    assert_eq!(to_krutidev($input), $expected, "input: {}", $input);
                }
            )*
        };
    }

    kt! {
        namaste: "नमस्ते" => "ueLrs";
        kya_haal_hai: "क्या हाल है" => "D;k gky gS";
        pradhanmantri: "प्रधानमंत्री" => "iz/kkuea=h";
        karyalay: "कार्यालय" => "dk;kZy;";
        vidyalay: "विद्यालय" => "fo|ky;";
        shiksha: "शिक्षा" => "f'k{kk";
        dharm: "धर्म" => "/keZ";
        sthiti: "स्थिति" => "fLFkfr";
        kripaya: "कृपया" => "—i;k";
        shri: "श्री" => "Jh";
        gyan: "ज्ञान" => "Kku";
        kshama: "क्षमा" => "{kek";
        tripura: "त्रिपुरा" => "f=iqjk";
        purv: "पूर्व" => "iwoZ";
        aavedan_patra: "आवेदन पत्र" => "vkosnu i=";
        jiladhikari: "जिलाधिकारी महोदय" => "ftykf/kdkjh egksn;";
        nivedan: "निवेदन है कि" => "fuosnu gS fd";
        priya: "प्रिय" => "fiz;";
        ki: "कि" => "fd";
        hindi_two_ways: "हिन्दी हिंदी" => "fgUnh fganh";
        uttar_pradesh: "उत्तर प्रदेश" => "mÙkj izns'k";
        vidyarthi: "विद्यार्थी" => "fo|kFkhZ";
        padhai_sadak: "पढ़ाई सड़क" => "i<+kbZ lM+d";
        precomposed_nukta: "\u{092A}\u{095D}\u{093E}\u{0908}" => "i<+kbZ";
        buddhi: "बुद्धि" => "cqf)";
        dvara: "द्वारा" => "}kjk";
        train: "ट्रेन" => "Vªsu";
        kram: "क्रम" => "Øe";
        paschim: "पश्चिम" => "if'pe";
        rashtrapati: "राष्ट्रपति" => "jk\"Vªifr";
        keerti: "कीर्ति" => "dhfrZ";
        dharmik: "धार्मिक" => "/kkfeZd";
        martya: "मर्त्य" => "eR;Z";
        karmachari: "कर्मचारी" => "deZpkjh";
        varshon: "वर्षों" => "o\"kksaZ";
        chihn_brahm: "चिह्न ब्रह्म" => "fpà czã";
        rupaye_roop: "रुपये रूप" => "#i;s :i";
        group: "ग्रुप" => "xzqi";
        office: "ऑफिस" => "v‚fQl";
        zindagi: "ज़िंदगी" => "ft+anxh";
        mujhe: "मुझे" => "eq>s";
        om: "ॐ" => "¬";
        sentence_question: "नमस्ते, आप कैसे हैं?" => "ueLrs] vki dSls gSa\\";
        sentence_danda: "यह मेरा घर है।" => ";g esjk ?kj gSA";
        double_danda: "॥ श्री गणेश ॥" => "AA Jh x.ks'k AA";
        digits_explicit_halant: "सन् २०२५" => "lu~ 2025";
        ascii_digits_kept: "दिनांक 12.05.2025" => "fnukad 12-05-2025";
        brackets_dash: "(क) - ख" => "¼d½ & [k";
        latin_unchanged: "BoloType ऐप" => "BoloType ,si";
        pure_ascii_fast_path: "Hello 123" => "Hello 123";
        drishti: "दृष्टि" => "–f\"V";
        aashirvad: "आशीर्वाद" => "vk'khokZn";
        tumhara: "तुम्हारा" => "rqEgkjk";
        ai_vowels: "ऐसा ओर औरत ऊपर ऋषि" => ",slk vksj vkSjr Åij _f\"k";
    }
}
