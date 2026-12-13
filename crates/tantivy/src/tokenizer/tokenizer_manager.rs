use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::tokenizer::tokenizer::TextAnalyzer;
use crate::tokenizer::{
    LowerCaser, RawTokenizer, RemoveLongFilter, SimpleTokenizer, WhitespaceTokenizer,
    RAW_TOKENIZER_NAME,
};

pub(crate) const DEFAULT_TOKENIZER_NAME: &str = "default";

/// The tokenizer manager serves as a store for
/// all of the pre-configured tokenizer pipelines.
///
/// By default, it is populated with the following managers.
///
/// - `raw` : does not process nor tokenize the text.
/// - `default` : Chops the text on according to whitespace and punctuation, removes tokens that are
///   too long, and lowercases tokens.
/// - `en_stem` : Like `default`, but also applies stemming on the resulting tokens. Stemming can
///   improve the recall of your search engine.
/// - `whitespace` : Splits the text on whitespaces.
#[derive(Clone)]
pub struct TokenizerManager {
    /// true: `register_restartable`.
    tokenizers: Arc<RwLock<HashMap<String, (TextAnalyzer, bool)>>>,
}

impl TokenizerManager {
    /// Creates an empty tokenizer manager.
    pub fn new() -> Self {
        Self {
            tokenizers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Registers a new tokenizer associated with a given name.
    pub fn register<T>(&self, tokenizer_name: &str, tokenizer: T)
    where TextAnalyzer: From<T> {
        self.insert(tokenizer_name, TextAnalyzer::from(tokenizer), false);
    }

    /// The same for a tokenizer that can start in the middle of a text (a change of Magpie, CHANGES-FROM-TANTIVY.md).
    /// The writer of a segment then reads a text that starts with the text of an earlier document only from there on.
    ///
    /// The promise: cut a text right after a word (`Token::offset_to`), at the end of the text or before an ASCII byte
    /// that is neither a letter nor a digit. Then
    /// - the words of the part before the cut are the words of the whole text that end there or before, whatever comes
    ///   after the cut;
    /// - the words of the part after the cut, read alone, are the other words of the text: the same words in the same
    ///   order, with positions that count from the position after the last word before the cut;
    /// - `Token::offset_to` is the true end of the word in the text, or 0 for a word that is not in the text.
    ///
    /// True for a tokenizer that looks at runs of letters and digits only. Not for one that gives the whole text as one
    /// word, or that looks over a space (shingles).
    pub fn register_restartable<T>(&self, tokenizer_name: &str, tokenizer: T)
    where TextAnalyzer: From<T> {
        self.insert(tokenizer_name, TextAnalyzer::from(tokenizer), true);
    }

    fn insert(&self, tokenizer_name: &str, tokenizer: TextAnalyzer, restartable: bool) {
        self.tokenizers
            .write()
            .expect("Acquiring the lock should never fail")
            .insert(tokenizer_name.to_string(), (tokenizer, restartable));
    }

    /// Was this tokenizer registered with `register_restartable`?
    pub(crate) fn is_restartable(&self, tokenizer_name: &str) -> bool {
        self.tokenizers
            .read()
            .expect("Acquiring the lock should never fail")
            .get(tokenizer_name)
            .is_some_and(|(_, restartable)| *restartable)
    }

    /// Accessing a tokenizer given its name.
    pub fn get(&self, tokenizer_name: &str) -> Option<TextAnalyzer> {
        self.tokenizers
            .read()
            .expect("Acquiring the lock should never fail")
            .get(tokenizer_name)
            .map(|(tokenizer, _)| tokenizer.clone())
    }
}

impl Default for TokenizerManager {
    /// Creates an `TokenizerManager` prepopulated with
    /// the default pre-configured tokenizers of `tantivy`.
    fn default() -> TokenizerManager {
        let manager = TokenizerManager::new();
        manager.register(RAW_TOKENIZER_NAME, RawTokenizer::default());
        manager.register(
            DEFAULT_TOKENIZER_NAME,
            TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(RemoveLongFilter::limit(40))
                .filter(LowerCaser)
                .build(),
        );
        #[cfg(feature = "stemmer")]
        {
            use crate::tokenizer::stemmer::{Language, Stemmer};
            manager.register(
                "en_stem",
                TextAnalyzer::builder(SimpleTokenizer::default())
                    .filter(RemoveLongFilter::limit(40))
                    .filter(LowerCaser) // The stemmer does not lowercase
                    .filter(Stemmer::new(Language::English))
                    .build(),
            );
        }
        manager.register("whitespace", WhitespaceTokenizer::default());
        manager
    }
}
