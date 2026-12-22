//! 文档分块。Markdown 以 ATX 标题为边界；纯文本按段落切分；超长按段落二次切分。

use std::path::Path;

/// 单个切片的最大字符数。需要保证纯中文切片也在嵌入模型的安全 token 数以内：
/// 400 字中文约 300–350 token，即使嵌入服务沿用默认物理 batch 512 也不会溢出
/// （此前 800 字约 560+ token，会触发 "input is too large ... batch size: 512"）。
pub const MAX_CHUNK_CHARS: usize = 400;

const PARAGRAPH_SEPARATOR_CHARS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub path: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Markdown,
    PlainText,
    /// PDF 仅用于识别扩展名，分块时按 `PlainText` 走（提取在 ingest 层）。
    Pdf,
    /// Word 文档（.docx）：正文由 ingest 层解包抽取，分块按段落聚合。
    Docx,
    /// 演示文稿（.pptx）：按页抽取正文文本，分块同 PDF 走段落聚合。
    Pptx,
    /// 电子表格（.xlsx）：按工作表抽成制表符分隔文本，分块同 PDF 走段落聚合。
    Xlsx,
    /// 图片（.png / .jpg / .jpeg / .webp）：由多模态模型 OCR 成 Markdown 文本后再分块。
    Image,
}

impl DocKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "txt" => Some(Self::PlainText),
            "pdf" => Some(Self::Pdf),
            "docx" => Some(Self::Docx),
            "pptx" => Some(Self::Pptx),
            "xlsx" => Some(Self::Xlsx),
            "png" | "jpg" | "jpeg" | "webp" => Some(Self::Image),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::PlainText => "plain-text",
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
            Self::Xlsx => "xlsx",
            Self::Image => "image",
        }
    }
}

pub fn chunk(content: &str, kind: DocKind) -> Vec<Chunk> {
    match kind {
        DocKind::Markdown => chunk_markdown(content),
        DocKind::PlainText => pack(None, split_paragraphs(content)),
        DocKind::Pdf | DocKind::Docx | DocKind::Pptx | DocKind::Xlsx => chunk_pdf(content),
        // OCR 抽取结果按 Markdown 处理：有标题按标题分段，无标题回落为普通段落聚合。
        DocKind::Image => chunk_markdown(content),
    }
}

/// PDF 混合分块：段落切分 → 标题切分 → 短段落聚合 → 长段落二次切分。
/// 标题是硬边界：≥2 个标题时按标题聚合，500 字阈值只在单元内部生效；不足则整篇聚合。
fn chunk_pdf(content: &str) -> Vec<Chunk> {
    let paragraphs = split_paragraphs(content);
    if paragraphs.is_empty() {
        return Vec::new();
    }

    let title_sequence = detect_title_sequence(&paragraphs);
    if title_sequence.len() < 2 {
        return pack_pdf_section(None, &paragraphs);
    }

    let mut chunks = Vec::new();

    // 首标题之前的正文：无归属标题，path 留 None。
    let first_title_idx = title_sequence[0].para_idx;
    if first_title_idx > 0 {
        chunks.extend(pack_pdf_section(None, &paragraphs[..first_title_idx]));
    }

    for (index, title) in title_sequence.iter().enumerate() {
        let body_start = title.para_idx + 1;
        let body_end = title_sequence
            .get(index + 1)
            .map(|next| next.para_idx)
            .unwrap_or(paragraphs.len());
        if body_start >= body_end {
            // 标题下无正文（连续标题）：不产出空 chunk，标题信息由相邻单元承载。
            continue;
        }
        chunks.extend(pack_pdf_section(
            Some(title.title.clone()),
            &paragraphs[body_start..body_end],
        ));
    }

    chunks
}

/// 单个聚合单元内部：短段落按 400 字聚合，超长段落（> 400 字）先刷出 buffer 再二次切分。
fn pack_pdf_section(path: Option<String>, paragraphs: &[String]) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut buffer = String::new();

    for paragraph in paragraphs {
        let text = paragraph.trim();
        if text.is_empty() {
            continue;
        }

        let paragraph_len = text.chars().count();

        // 长段落二次切分（> 400 字）
        if paragraph_len > PDF_LONG_PARAGRAPH_THRESHOLD {
            if !buffer.is_empty() {
                chunks.push(Chunk {
                    path: path.clone(),
                    text: std::mem::take(&mut buffer),
                });
            }
            chunks.extend(split_long_paragraph(text, path.clone()));
            continue;
        }

        if buffer.is_empty() {
            buffer.push_str(text);
            continue;
        }

        let buffer_len = buffer.chars().count();
        if buffer_len + PARAGRAPH_SEPARATOR_CHARS + paragraph_len <= PDF_TARGET_CHUNK_CHARS {
            buffer.push_str("\n\n");
            buffer.push_str(text);
        } else {
            chunks.push(Chunk {
                path: path.clone(),
                text: std::mem::take(&mut buffer),
            });
            buffer.push_str(text);
        }
    }

    if !buffer.is_empty() {
        chunks.push(Chunk { path, text: buffer });
    }

    chunks
}


/// PDF 分块参数：与 MAX_CHUNK_CHARS 一致，保证任意切片都能通过 512 token 物理 batch 的嵌入服务
const PDF_TARGET_CHUNK_CHARS: usize = 400;  // 目标 chunk 大小（≤ 400 字）
const PDF_LONG_PARAGRAPH_THRESHOLD: usize = PDF_TARGET_CHUNK_CHARS;  // 超过目标块大小即二次切分（硬上限 400 字）
const PDF_SPLIT_SIZE: usize = 400;  // 二次切分窗口大小
const PDF_SPLIT_OVERLAP: usize = 48;  // 二次切分重叠

/// 对超长段落进行二次切分（固定 size + overlap）。
fn split_long_paragraph(text: &str, title: Option<String>) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    
    if len <= PDF_SPLIT_SIZE {
        chunks.push(Chunk {
            path: title,
            text: text.to_string(),
        });
        return chunks;
    }
    
    let mut start = 0;
    while start < len {
        let end = (start + PDF_SPLIT_SIZE).min(len);
        let chunk_text: String = chars[start..end].iter().collect();
        chunks.push(Chunk {
            path: title.clone(),
            text: chunk_text,
        });
        
        if end >= len {
            break;
        }
        start += PDF_SPLIT_SIZE - PDF_SPLIT_OVERLAP;
    }
    
    chunks
}

/// 标题信息：段落索引 + 标题文本
struct TitleInfo {
    para_idx: usize,
    title: String,
}

/// 检测标题序列（尽力而为）。
/// 候选标题：单行、长度 < 30 字、形如 `^\d+(\.\d+)*\s+` 或 `^第[一二三四五六七八九十]+[章节]`。
fn detect_title_sequence(paragraphs: &[String]) -> Vec<TitleInfo> {
    let mut titles = Vec::new();
    
    for (idx, paragraph) in paragraphs.iter().enumerate() {
        let lines: Vec<&str> = paragraph.lines().collect();
        if lines.len() != 1 {
            continue;  // 标题应为单行
        }
        
        let line = lines[0].trim();
        if line.is_empty() || line.chars().count() > 30 {
            continue;
        }
        
        // 检查是否匹配标题模式
        if is_numbered_title(line) || is_chinese_chapter_title(line) {
            titles.push(TitleInfo {
                para_idx: idx,
                title: line.to_string(),
            });
        }
    }
    
    titles
}

/// 检查是否为数字编号标题（如 "1. 引言"、"1.1 背景"、"1.1.1 小节"）
fn is_numbered_title(line: &str) -> bool {
    let mut chars = line.chars().peekable();
    
    // 必须有至少一个数字
    if !chars.peek().map_or(false, |c| c.is_ascii_digit()) {
        return false;
    }
    
    // 解析 数字(.数字)* 模式
    loop {
        // 消耗数字
        while chars.peek().map_or(false, |c| c.is_ascii_digit()) {
            chars.next();
        }
        
        // 检查后面是点号还是空格
        match chars.peek() {
            Some(&'.') => {
                chars.next();  // consume '.'
                // 点号后可以是数字（继续多级编号）或空格（单级编号结束）
                match chars.peek() {
                    Some(&c) if c.is_ascii_digit() => {
                        // 继续循环解析下一级数字
                    }
                    Some(&' ') => {
                        chars.next();  // consume space
                        // 空格后必须有非空内容
                        return chars.peek().map_or(false, |c| !c.is_whitespace());
                    }
                    _ => return false,  // 点号后既不是数字也不是空格，无效
                }
            }
            Some(&' ') => {
                chars.next();  // consume space
                // 空格后必须有非空内容
                return chars.peek().map_or(false, |c| !c.is_whitespace());
            }
            _ => return false,  // 既不是点号也不是空格，无效
        }
    }
}

/// 检查是否为中文章节标题（如 "第一章"、"第十一章"、"第1章"、"第二十节 极限"）。
fn is_chinese_chapter_title(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('第') else {
        return false;
    };
    let Some((pos, suffix)) = rest
        .char_indices()
        .find(|(_, c)| matches!(*c, '章' | '节' | '篇'))
    else {
        return false;
    };
    let numeral = &rest[..pos];
    if numeral.is_empty()
        || !numeral.chars().all(|c| {
            matches!(
                c,
                '零' | '〇' | '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千'
            ) || c.is_ascii_digit()
        })
    {
        return false;
    }
    // 标题后缀之后要么结束，要么是分隔符（空格 / 冒号 / 顿号 / 点号 / 括号 / 破折号）；
    // 排除「第一节课」这类普通正文。
    let after = &rest[pos + suffix.len_utf8()..];
    after.is_empty()
        || after
            .chars()
            .next()
            .map(|c| {
                c.is_whitespace()
                    || matches!(c, '：' | ':' | '.' | '、' | '·' | '（' | '(' | '—' | '-')
            })
            .unwrap_or(false)
}


fn chunk_markdown(content: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut body: Vec<String> = Vec::new();
    let mut in_fence = false;
    // 是否已见过至少一个标题：用于区分"无标题文档"与"首标题前正文"
    let mut seen_first_heading = false;

    for line in content.lines() {
        // 围栏代码块内的 `#` 不是标题，需要原样保留
        if is_fence_delimiter(line) {
            in_fence = !in_fence;
            body.push(line.to_string());
            continue;
        }

        if in_fence {
            body.push(line.to_string());
            continue;
        }

        match parse_atx_heading(line) {
            Some((level, title)) => {
                flush_section(&mut chunks, &stack, &mut body, !seen_first_heading);
                seen_first_heading = true;
                stack.truncate(level - 1);
                stack.push((level, title));
            }
            None => body.push(line.to_string()),
        }
    }

    // 刷出剩余正文：见过标题则算路径；从未见过则 path 为 None（ingest 层兜底）。
    flush_section(&mut chunks, &stack, &mut body, false);
    chunks
}

/// 把累积正文按所属标题路径切分并写入；`pre_heading` 时路径为 `"（前言）"`，保证非空。
fn flush_section(
    chunks: &mut Vec<Chunk>,
    stack: &[(usize, String)],
    body: &mut Vec<String>,
    pre_heading: bool,
) {
    if body.is_empty() {
        return;
    }

    let text = body.join("\n");
    body.clear();

    let path = if pre_heading {
        Some("（前言）".to_string())
    } else {
        heading_path(stack)
    };
    chunks.extend(pack(path, split_paragraphs(&text)));
}

fn heading_path(stack: &[(usize, String)]) -> Option<String> {
    let segments: Vec<&str> = stack
        .iter()
        .map(|(_, title)| title.as_str())
        .filter(|title| !title.is_empty())
        .collect();

    if segments.is_empty() {
        None
    } else {
        Some(segments.join(" > "))
    }
}

/// 解析 ATX 标题；遵循 CommonMark：`#` 后必须空格，`#hashtag` / `####### x` 不算。
fn parse_atx_heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let level = trimmed.chars().take_while(|c| *c == '#').count();

    if level == 0 || level > 6 {
        return None;
    }

    // '#' 是 ASCII，字节索引与字符计数一致
    let rest = &trimmed[level..];
    if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
        return None;
    }

    let title = rest.trim().trim_end_matches('#').trim();
    Some((level, title.to_string()))
}

fn is_fence_delimiter(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}


fn split_paragraphs(text: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut current: Vec<&str> = Vec::new();

    for line in text.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join("\n"));
                current.clear();
            }
        } else {
            current.push(line);
        }
    }

    if !current.is_empty() {
        paragraphs.push(current.join("\n"));
    }

    paragraphs
}

fn pack(path: Option<String>, paragraphs: Vec<String>) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut buffer = String::new();

    for paragraph in paragraphs {
        let paragraph = paragraph.trim();
        if paragraph.is_empty() {
            continue;
        }

        let paragraph_len = paragraph.chars().count();

        // 超长段落（Markdown / 纯文本里常见的一整段长文）此前会整段保留成块，
        // 800 字以上可能超过嵌入服务的物理 batch 导致整份文档摄入失败；这里与 PDF 一样做二次切分。
        if paragraph_len > MAX_CHUNK_CHARS {
            if !buffer.is_empty() {
                chunks.push(Chunk {
                    path: path.clone(),
                    text: std::mem::take(&mut buffer),
                });
            }
            chunks.extend(split_long_paragraph(paragraph, path.clone()));
            continue;
        }

        if buffer.is_empty() {
            buffer.push_str(paragraph);
            continue;
        }

        let buffer_len = buffer.chars().count();
        if buffer_len + PARAGRAPH_SEPARATOR_CHARS + paragraph_len <= MAX_CHUNK_CHARS {
            buffer.push_str("\n\n");
            buffer.push_str(paragraph);
        } else {
            chunks.push(Chunk {
                path: path.clone(),
                text: std::mem::take(&mut buffer),
            });
            buffer.push_str(paragraph);
        }
    }

    if !buffer.is_empty() {
        chunks.push(Chunk { path, text: buffer });
    }

    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_atx_headings_strictly() {
        assert_eq!(parse_atx_heading("# 标题"), Some((1, "标题".into())));
        assert_eq!(parse_atx_heading("### 3.2 路由"), Some((3, "3.2 路由".into())));
        assert_eq!(parse_atx_heading("## 带闭合井号 ##"), Some((2, "带闭合井号".into())));
        assert_eq!(parse_atx_heading("#hashtag"), None);
        assert_eq!(parse_atx_heading("####### 七级"), None);
        assert_eq!(parse_atx_heading("正文 # 不是标题"), None);
    }

    #[test]
    fn builds_heading_path() {
        let doc = "# 第三章\n\n引言。\n\n## 3.2 路由\n\n路由正文。\n";
        let chunks = chunk(doc, DocKind::Markdown);

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].path.as_deref(), Some("第三章"));
        assert_eq!(chunks[0].text, "引言。");
        assert_eq!(chunks[1].path.as_deref(), Some("第三章 > 3.2 路由"));
        assert_eq!(chunks[1].text, "路由正文。");
    }

    #[test]
    fn splits_oversized_section_by_paragraph() {
        let para = "字".repeat(300);
        let doc = format!("# 标题\n\n{para}\n\n{para}\n\n{para}\n");

        let chunks = chunk(&doc, DocKind::Markdown);
        // 300 + 2 + 300 > 400，因此每段独立成块
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|c| c.text.chars().count() == 300));
    }

    #[test]
    fn splits_oversized_single_paragraph() {
        let para = "字".repeat(1200);
        let doc = format!("# 标题\n\n{para}\n");

        let chunks = chunk(&doc, DocKind::Markdown);
        assert!(chunks.len() >= 3, "超长单段必须被二次切分，实际 {} 块", chunks.len());
        assert!(
            chunks.iter().all(|c| c.text.chars().count() <= MAX_CHUNK_CHARS),
            "每块不得超过 MAX_CHUNK_CHARS"
        );
        assert!(chunks.iter().all(|c| c.path.as_deref() == Some("标题")));
    }

    #[test]
    fn plain_text_long_paragraph_is_split_within_limit() {
        let doc = "字".repeat(5000);
        let chunks = chunk(&doc, DocKind::PlainText);

        assert!(chunks.len() >= 10);
        assert!(chunks.iter().all(|c| c.text.chars().count() <= MAX_CHUNK_CHARS));
        assert!(chunks.iter().all(|c| c.path.is_none()));
    }

    #[test]
    fn ignores_headings_inside_code_fences() {
        let doc = "# 标题\n\n```bash\n# 这是注释不是标题\necho hi\n```\n\n尾段。\n";
        let chunks = chunk(doc, DocKind::Markdown);

        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].path.as_deref(), Some("标题"));
        assert!(chunks[0].text.contains("# 这是注释不是标题"));
    }

    #[test]
    fn plain_text_has_no_heading_path() {
        let doc = "第一段。\n\n第二段。\n";
        let chunks = chunk(doc, DocKind::PlainText);

        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].path, None);
        assert_eq!(chunks[0].text, "第一段。\n\n第二段。");
    }

    #[test]
    fn markdown_without_headings_returns_none_paths() {
        let doc = "这是第一段。\n\n这是第二段。\n";
        let chunks = chunk(doc, DocKind::Markdown);

        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].path, None, "无标题文档的 chunk path 应为 None");
        assert_eq!(chunks[0].text, "这是第一段。\n\n这是第二段。");
    }

    /// 标题跳级（# 直接到 ###）：路径保留跳级前的层级，不丢失祖先
    #[test]
    fn heading_level_skip_preserves_ancestors() {
        let doc = "# 第一章\n\n第一章正文。\n\n### 1.1.1 小节\n\n小节正文。\n";
        let chunks = chunk(doc, DocKind::Markdown);

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].path.as_deref(), Some("第一章"));
        assert_eq!(chunks[1].path.as_deref(), Some("第一章 > 1.1.1 小节"));
    }

    #[test]
    fn content_before_first_heading_gets_preface_path() {
        let doc = "这是前言段落。\n\n# 第一章\n\n第一章正文。\n";
        let chunks = chunk(doc, DocKind::Markdown);

        assert_eq!(chunks.len(), 2);
        assert_eq!(
            chunks[0].path.as_deref(),
            Some("（前言）"),
            "首标题前的正文应标记为前言"
        );
        assert_eq!(chunks[0].text, "这是前言段落。");
        assert_eq!(chunks[1].path.as_deref(), Some("第一章"));
    }

    /// PDF 分块：长段落触发二次切分
    #[test]
    fn pdf_long_paragraph_triggers_secondary_split() {
        let long_para = "字".repeat(2500);
        let doc = format!("1. 概述\n\n{}\n", long_para);
        let chunks = chunk(&doc, DocKind::Pdf);
        
        assert!(chunks.len() >= 3, "长段落应被切分为至少 3 个 chunk，实际 {}", chunks.len());
        assert!(
            chunks.iter().all(|c| c.text.chars().count() <= MAX_CHUNK_CHARS),
            "每个 chunk 不应超过 MAX_CHUNK_CHARS"
        );
        assert!(chunks.iter().all(|c| c.text.chars().count() <= 400), "每个 chunk 不应超过 400 字");
    }

    /// PDF 分块：短段落聚合
    #[test]
    fn pdf_short_paragraphs_are_aggregated() {
        let mut doc = String::from("1. 要点\n\n");
        for i in 0..20 {
            doc.push_str(&format!("这是第 {} 个短段落。\n\n", i));
        }
        
        let chunks = chunk(&doc, DocKind::Pdf);
        assert!(chunks.len() < 20, "短段落应被聚合，chunk 数应远小于 20，实际 {}", chunks.len());
    }

    /// PDF 分块：标题识别
    #[test]
    fn pdf_title_detection_works() {
        let doc = "1. 引言\n\n引言内容。\n\n1.1 背景\n\n背景内容。\n\n1.1.1 细节\n\n细节内容。\n";
        let chunks = chunk(doc, DocKind::Pdf);
        
        println!("Chunks: {}", chunks.len());
        for (i, chunk) in chunks.iter().enumerate() {
            println!("  Chunk {}: path={:?}, text={}", i, chunk.path, chunk.text);
        }
        
        assert!(chunks.len() >= 3);
        // 验证 chunk_path 包含标题
        let paths: Vec<Option<String>> = chunks.iter().map(|c| c.path.clone()).collect();
        assert!(paths.iter().any(|p| p.as_deref() == Some("1. 引言")), "应包含标题 '1. 引言'，实际 paths: {:?}", paths);
    }

    /// PDF 分块：无标题文档回退到 None
    #[test]
    fn pdf_without_titles_returns_none_paths() {
        let doc = "这是第一段。\n\n这是第二段。\n\n这是第三段。\n";
        let chunks = chunk(doc, DocKind::Pdf);
        
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].path, None, "无标题文档的 chunk_path 应为 None");
    }

    /// 标题是硬边界：8 段 / 3 级标题必须按标题切分，相邻 chunk 的 chunk_path 不得相同（证明没有跨标题合并）。
    #[test]
    fn pdf_with_titles_splits_by_heading() {
        let doc = "1. 引言\n\n\
                   本项目旨在探索混合检索系统的优化策略。通过结合关键词检索与向量检索，我们期望在准确率和召回率之间取得平衡。\n\n\
                   1.1 背景\n\n\
                   传统的检索方法主要依赖关键词匹配，但在语义理解方面存在局限。近年来，向量检索技术的兴起为解决这一问题提供了新的思路。\n\n\
                   1.1.1 关键词检索的局限\n\n\
                   关键词检索无法处理同义词、近义词等问题，导致召回率受限。\n\n\
                   1.2 目标\n\n\
                   本项目的核心目标是构建一个端到端的混合检索原型，支持文档摄入、分块、嵌入、检索与重排。";

        let chunks = chunk(doc, DocKind::Pdf);
        let paths: Vec<Option<String>> = chunks.iter().map(|c| c.path.clone()).collect();

        assert_eq!(chunks.len(), 4, "应按 4 个标题切分为 4 个 chunk，实际 {paths:?}");
        assert_eq!(
            paths,
            vec![
                Some("1. 引言".to_string()),
                Some("1.1 背景".to_string()),
                Some("1.1.1 关键词检索的局限".to_string()),
                Some("1.2 目标".to_string()),
            ],
            "每个 chunk 的 chunk_path 应对应其所属标题"
        );
        for pair in chunks.windows(2) {
            assert_ne!(
                pair[0].path, pair[1].path,
                "相邻 chunk 的 chunk_path 不应相同（跨标题合并）"
            );
        }
        // 标题行本身不进正文，正文只保留该节内容
        assert!(!chunks[0].text.contains("1.1 背景"));
    }

    /// 标题优先于聚合阈值：两节各不足 100 字、合计远小于 500 字，也不得合并成 1 个 chunk。
    #[test]
    fn pdf_titles_take_priority_over_aggregation() {
        let doc = "1. 第一节\n\n这一节只有一句话。\n\n2. 第二节\n\n这一节也只有一句话。\n";
        let chunks = chunk(doc, DocKind::Pdf);

        assert_eq!(chunks.len(), 2, "标题边界必须优先于 500 字聚合阈值");
        assert_eq!(chunks[0].path.as_deref(), Some("1. 第一节"));
        assert_eq!(chunks[1].path.as_deref(), Some("2. 第二节"));
    }

    /// 无标题长文档回归：仍按 500 字聚合、path 全为 None（与上一轮一致）。
    #[test]
    fn pdf_no_titles_still_aggregates() {
        let paragraph = "字".repeat(80);
        let doc = vec![paragraph.as_str(); 8].join("\n\n");

        let chunks = chunk(&doc, DocKind::Pdf);

        // 4 段 = 320 字 + 3 个分隔符 = 326 ≤ 400，第 5 段触发刷出，剩余 4 段成一块
        assert_eq!(chunks.len(), 2, "无标题文档应按 400 字阈值聚合");
        assert!(
            chunks.iter().all(|c| c.path.is_none()),
            "无标题文档的 chunk_path 应全为 None"
        );
        assert!(chunks[0].text.chars().count() <= 400);
    }

    /// 仅 1 个标题：不足以构成标题结构，退回整篇聚合且 path 为 None（由 ingest 用 stem 兜底）。
    #[test]
    fn pdf_single_title_falls_back_to_plain_aggregation() {
        let doc = "1. 概述\n\n正文一。\n\n正文二。\n";
        let chunks = chunk(doc, DocKind::Pdf);

        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].path, None, "标题不足 2 个时应回退到 None");
    }

    /// PDF 分块：中文混合英文
    #[test]
    fn pdf_chinese_mixed_with_english() {
        let doc = "1. 技术架构\n\n本系统使用 Rust + Axum 构建后端，React 19 构建前端。\n\n2. 嵌入模型\n\n选用 BGE-M3，维度 1024。\n";
        let chunks = chunk(doc, DocKind::Pdf);
        
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|c| !c.text.is_empty()));
    }

    /// MD/TXT 回归：PlainText 分块路径零变化
    #[test]
    fn image_kind_is_recognized_and_chunked_as_markdown() {
        for ext in ["png", "jpg", "jpeg", "webp"] {
            let path = std::path::PathBuf::from(format!("photos/question.{ext}"));
            assert_eq!(DocKind::from_path(&path), Some(DocKind::Image));
        }
        assert_eq!(DocKind::Image.as_str(), "image");
        let chunks = chunk("# 题目\n\n已知 $x^2=4$，求 $x$。", DocKind::Image);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].path.as_deref(), Some("题目"));
    }

    #[test]
    fn plain_text_chunking_unchanged() {
        let doc = "第一段。\n\n第二段。\n\n第三段。\n";
        let chunks = chunk(doc, DocKind::PlainText);
        
        // PlainText 应保持原有行为：所有段落合并为 1 个 chunk（因为总长 < 400）
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].path, None);
        assert_eq!(chunks[0].text, "第一段。\n\n第二段。\n\n第三段。");
    }
}
