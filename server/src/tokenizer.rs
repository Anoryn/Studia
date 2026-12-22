//! 中文分词（jieba-rs 默认词典，HMM 开启）。`Jieba` 构建需加载词典，故启动时建一次共享。

use jieba_rs::Jieba;

pub struct Tokenizer {
    jieba: Jieba,
}

impl Tokenizer {
    pub fn new() -> Self {
        Self {
            jieba: Jieba::new(),
        }
    }

    /// 分词并归一化：转小写、去首尾空白、丢弃纯标点 token。
    pub fn tokenize(&self, text: &str) -> Vec<String> {
        self.jieba
            .cut(text, true)
            .into_iter()
            .map(|token| token.word.trim().to_lowercase())
            .filter(|word| word.chars().any(char::is_alphanumeric))
            .collect()
    }
}

impl Default for Tokenizer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_chinese_and_drops_punctuation() {
        let tokenizer = Tokenizer::new();
        let tokens = tokenizer.tokenize("混合检索：向量 + BM25。");

        assert!(tokens.contains(&"混合".to_string()));
        assert!(tokens.contains(&"检索".to_string()));
        assert!(tokens.contains(&"bm25".to_string()));
        assert!(!tokens.iter().any(|t| t == "：" || t == "。" || t == "+"));
    }

    #[test]
    fn lowercases_english_terms() {
        let tokenizer = Tokenizer::new();
        let tokens = tokenizer.tokenize("Transformer 架构");
        assert!(tokens.contains(&"transformer".to_string()));
    }
}
