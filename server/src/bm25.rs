//! 内存 BM25（Okapi BM25）索引。不用 `bm25` crate：其分词器不处理中文。

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

pub const K1: f64 = 1.5;

pub const B: f64 = 0.75;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bm25Hit {
    pub doc_index: usize,
    pub score: f64,
}

pub struct Bm25Index {
    term_freqs: Vec<HashMap<String, u32>>,
    doc_lengths: Vec<u32>,
    postings: HashMap<String, Vec<u32>>,
    avgdl: f64,
    k1: f64,
    b: f64,
}

impl Bm25Index {
    pub fn build(tokenized_docs: Vec<Vec<String>>) -> Self {
        let doc_count = tokenized_docs.len();

        let mut term_freqs = Vec::with_capacity(doc_count);
        let mut doc_lengths = Vec::with_capacity(doc_count);
        let mut postings: HashMap<String, Vec<u32>> = HashMap::new();

        for (doc_index, tokens) in tokenized_docs.into_iter().enumerate() {
            let mut frequencies: HashMap<String, u32> = HashMap::new();
            for token in tokens {
                *frequencies.entry(token).or_insert(0) += 1;
            }

            doc_lengths.push(frequencies.values().sum::<u32>());

            for term in frequencies.keys() {
                postings
                    .entry(term.clone())
                    .or_default()
                    .push(doc_index as u32);
            }

            term_freqs.push(frequencies);
        }

        let avgdl = if doc_count == 0 {
            0.0
        } else {
            doc_lengths.iter().map(|len| f64::from(*len)).sum::<f64>() / doc_count as f64
        };

        Self {
            term_freqs,
            doc_lengths,
            postings,
            avgdl,
            k1: K1,
            b: B,
        }
    }

    pub fn len(&self) -> usize {
        self.term_freqs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.term_freqs.is_empty()
    }

    /// 返回得分最高的前 `limit` 篇，按分数降序（同分按下标升序）。
    pub fn search(&self, query_tokens: &[String], limit: usize) -> Vec<Bm25Hit> {
        if self.is_empty() || self.avgdl <= 0.0 || limit == 0 {
            return Vec::new();
        }

        let doc_count = self.len() as f64;
        let mut scores: HashMap<u32, f64> = HashMap::new();
        let mut visited: HashSet<&str> = HashSet::new();

        for term in query_tokens {
            // 查询词去重，避免同一词重复累加
            if !visited.insert(term.as_str()) {
                continue;
            }

            let Some(doc_ids) = self.postings.get(term.as_str()) else {
                continue;
            };

            // Lucene 风格 IDF：ln(1 + (N - df + 0.5) / (df + 0.5))
            // 相比经典 Robertson-Sparck Jones 形式，天然非负，
            // 避免高频词在语料较小时产生负分、压低整体排序质量。
            let doc_freq = doc_ids.len() as f64;
            let idf = (1.0 + (doc_count - doc_freq + 0.5) / (doc_freq + 0.5)).ln();

            for &doc_id in doc_ids {
                let term_freq = self.term_freqs[doc_id as usize]
                    .get(term.as_str())
                    .copied()
                    .unwrap_or(0) as f64;

                if term_freq == 0.0 {
                    continue;
                }

                let doc_len = f64::from(self.doc_lengths[doc_id as usize]);
                let denominator =
                    term_freq + self.k1 * (1.0 - self.b + self.b * doc_len / self.avgdl);
                let contribution = idf * (term_freq * (self.k1 + 1.0)) / denominator;

                *scores.entry(doc_id).or_insert(0.0) += contribution;
            }
        }

        let mut hits: Vec<Bm25Hit> = scores
            .into_iter()
            .map(|(doc_index, score)| Bm25Hit {
                doc_index: doc_index as usize,
                score,
            })
            .collect();

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.doc_index.cmp(&b.doc_index))
        });
        hits.truncate(limit);
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn ranks_matching_documents_first() {
        let docs = vec![
            tokens("检索 架构 混合 检索"),
            tokens("向量 数据库 存储"),
            tokens("检索 结果 排序"),
        ];
        let index = Bm25Index::build(docs);

        let hits = index.search(&tokens("检索"), 10);
        assert_eq!(hits.len(), 2);
        // 词频更高且文档更短的 0 号文档应排第一
        assert_eq!(hits[0].doc_index, 0);
        assert!(hits[0].score > hits[1].score);
    }

    #[test]
    fn returns_empty_for_unknown_terms() {
        let index = Bm25Index::build(vec![tokens("检索 架构")]);
        assert!(index.search(&tokens("完全 不相干"), 10).is_empty());
    }

    #[test]
    fn duplicate_query_terms_count_once() {
        let index = Bm25Index::build(vec![tokens("检索 架构"), tokens("向量 存储")]);

        let once = index.search(&tokens("检索"), 10);
        let twice = index.search(&tokens("检索 检索"), 10);
        assert_eq!(once[0].score, twice[0].score);
    }

    #[test]
    fn handles_empty_corpus() {
        let index = Bm25Index::build(Vec::new());
        assert!(index.is_empty());
        assert!(index.search(&tokens("检索"), 10).is_empty());
    }
}
