import { Button, Progress } from "@mantine/core";
import { IconArrowRight, IconBooks, IconFeather, IconFileSearch, IconFileText, IconMessageCircle, IconUpload } from "@tabler/icons-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { listDocuments } from "../lib/api";
import { homeQuestions } from "../lib/homeQuestions";
import { paperProgress, paperWordCount, type Paper } from "../lib/paper";
import { useHistoryStore } from "../stores/historyStore";
import { usePaperStore } from "../stores/paperStore";
import type { DocumentItem } from "../types/document";
import { formatRelativeTime } from "../types/session";
import "../styles/home.css";

interface HomeItem {
  to: string;
  title: string;
  icon: ReactNode;
}

interface HomeProject extends HomeItem {
  updatedAt: number;
  status: string;
  inProgress: boolean;
}

function displayTitle(value: unknown, fallback: string): string {
  if (typeof value !== "string") return fallback;
  // 已保存的内容仍可在对应页面打开。首页只替换无法辨认的显示标题。
  const title = value.replace(/[\p{Cc}\u202A-\u202E\u2066-\u2069]/gu, " ").replace(/\s+/g, " ").trim();
  if (/^[?？]\s*是$/u.test(title) || title.includes("\uFFFD")) return fallback;
  return /[\p{L}\p{N}\p{S}]/u.test(title) ? title : fallback;
}

function HomeRow({ to, icon, children, className }: { to: string; icon: ReactNode; children: string; className?: string }) {
  return (
    <Link to={to} className={className ? "home-row " + className : "home-row"}>
      {icon}
      <span title={children}>{children}</span>
      <IconArrowRight className="home-arrow" size={16} aria-hidden="true" />
    </Link>
  );
}

function writingProgress(paper: Paper) {
  const words = paperWordCount(paper);
  const target = Number.isFinite(paper.targetWords) && paper.targetWords > 0 ? paper.targetWords : 0;
  const progress = target > 0 ? paperProgress(paper) : 0;
  return { words, target, progress, label: words > 0 && target > 0 && progress === 0 ? "<1%" : progress + "%" };
}

function PaperProgress({ paper, to }: { paper: Paper; to: string }) {
  const { words, target, progress, label } = writingProgress(paper);
  return (
    <Link
      to={to}
      className="home-paper"
      data-progress-started={target > 0 && words > 0}
    >
      <div className="home-paper-title">
        <strong>{displayTitle(paper.title, "未命名论文")}</strong>
        <span>{target ? label : "未设字数目标"}</span>
      </div>
      {target > 0 && <Progress value={progress} size={6} aria-label="写作字数进度" aria-valuetext={label} />}
      <p>
        {paper.stage === "done" ? "已完成" : words ? "写作中" : "尚未开始写作"}
        {" · "}{words.toLocaleString()}{target ? " / " + target.toLocaleString() : ""} 字
      </p>
    </Link>
  );
}

export default function HomePage() {
  const sessions = useHistoryStore((state) => state.sessions);
  const papers = usePaperStore((state) => state.papers);
  const [documents, setDocuments] = useState<DocumentItem[] | null>(null);
  const [documentsUnavailable, setDocumentsUnavailable] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    listDocuments(undefined, { recent: true, signal: controller.signal }).then((items) => {
      if (controller.signal.aborted) return;
      if (!Array.isArray(items)) {
        setDocumentsUnavailable(true);
        return;
      }
      setDocuments(items.filter((item) => typeof item?.source === "string" && item.source.trim() !== ""));
    }).catch(() => {
      if (!controller.signal.aborted) setDocumentsUnavailable(true);
    });
    return () => controller.abort();
  }, []);

  const recentChats: HomeProject[] = useMemo(() => sessions
    .filter((session) => session.messages.length > 0)
    .map((session) => {
      const lastMessage = session.messages.at(-1);
      const updatedAt = Number.isFinite(session.updatedAt) ? session.updatedAt : 0;
      const status = lastMessage?.status;
      const inProgress = lastMessage?.role === "user" || status === "streaming" || status === "reconnecting" || status === "error";
      return {
        to: "/chat?session=" + encodeURIComponent(session.id),
        title: displayTitle(session.title, "未命名对话"),
        updatedAt,
        inProgress,
        status: (status === "error" ? "回复已中断" : "最近对话") + (updatedAt > 0 ? " · " + formatRelativeTime(updatedAt) : ""),
        icon: <IconMessageCircle size={18} aria-hidden="true" />,
      };
    }), [sessions]);

  const recentPapers = useMemo(() => [...papers].sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)), [papers]);
  const currentPaper = recentPapers.find((paper) => paper.stage === "writing") ?? recentPapers[0];
  const currentPaperTo = currentPaper ? "/papers?id=" + encodeURIComponent(currentPaper.id) : "";
  const paperLinks: HomeProject[] = recentPapers.map((paper) => {
    const { words, target, label } = writingProgress(paper);
    return {
      to: "/papers?id=" + encodeURIComponent(paper.id),
      title: displayTitle(paper.title, "未命名论文"),
      updatedAt: Date.parse(paper.updatedAt) || 0,
      inProgress: paper.stage === "writing",
      status: [
        paper.stage === "done" ? "已完成" : words > 0 ? "写作中" : "尚未开始写作",
        target ? "字数进度 " + label : words.toLocaleString() + " 字",
      ].join(" · "),
      icon: <IconFeather size={18} aria-hidden="true" />,
    };
  });
  const documentLinks: HomeItem[] = (documents ?? []).slice(0, 2).map((document) => ({
    to: "/documents?source=" + encodeURIComponent(document.source),
    title: displayTitle(document.source, "未命名文档"),
    icon: <IconFileText size={18} aria-hidden="true" />,
  }));
  const projects = [...recentChats, ...paperLinks].sort((a, b) => b.updatedAt - a.updatedAt);
  const recentProject = projects.find((project) => project.inProgress) ?? projects[0];
  const latestDocument = documentLinks[0];
  const resume = recentProject ?? latestDocument;
  const visibleProjects = projects.filter((project) => project.to !== resume?.to).slice(0, 3);
  const hasData = Boolean(resume);

  const latestCitation = useMemo(() => {
    for (const session of [...sessions].sort((a, b) => b.updatedAt - a.updatedAt)) {
      const message = [...session.messages].reverse().find(
        (item) => item.role === "assistant" && (item.citations?.length ?? 0) > 0,
      );
      const citation = message?.citations?.[0];
      if (citation) {
        return "/chat?session=" + encodeURIComponent(session.id) + "&chunk=" + encodeURIComponent(citation.id);
      }
    }
    return "/documents";
  }, [sessions]);

  const steps = [
    { icon: IconBooks, title: "整理资料", text: "把与研究主题相关的论文放进知识库。", to: "/documents" },
    { icon: IconMessageCircle, title: "带着问题读", text: "在对话中提出疑问，找出相关段落。", to: "/chat?new=1" },
    { icon: IconFileSearch, title: "回看原文", text: "顺着引用阅读上下文，核对作者原意。", to: latestCitation },
    { icon: IconFeather, title: "写下见解", text: "把观点写进草稿，用证据支撑它。", to: "/papers?new=1" },
  ];

  return (
    <div className="ls-page ls-scroll home-page">
      <div className="home-layout" data-mode={hasData ? "workbench" : "welcome"}>
        <header className="home-hero">
          <div className="home-hero-content">
            <h1 className="ls-title">{hasData ? "继续最近" : "欢迎来到 Studia"}</h1>
            <p className="home-hero-status">
              {resume ? recentProject?.status ?? "最近加入知识库的文档" : "从一篇文档开始，阅读、提问，再写下自己的见解。"}
            </p>
            {resume ? (
              <HomeRow to={resume.to} icon={resume.icon}>{resume.title}</HomeRow>
            ) : (
              <Button component={Link} to="/documents?upload=1" leftSection={<IconUpload size={17} aria-hidden="true" />}>
                上传第一篇文档
              </Button>
            )}
          </div>
          <div className="home-landscape" aria-hidden="true" />
        </header>

        <section className="home-guide home-panel">
          <h2>{hasData ? "最近项目" : "学习路径"}</h2>
          {hasData ? (
            <>
              {visibleProjects.length > 0 ? (
                <ul className="home-list home-projects">
                  {visibleProjects.map((item) => (
                    <li key={item.to}><HomeRow to={item.to} icon={item.icon}>{item.title}</HomeRow></li>
                  ))}
                </ul>
              ) : (
                <p className="home-projects home-muted">新建的对话和论文草稿会出现在这里。</p>
              )}
              <div className="home-project-actions">
                <Link to="/chat?new=1"><IconMessageCircle size={16} aria-hidden="true" />新对话</Link>
                <Link to="/papers"><IconFeather size={16} aria-hidden="true" />论文列表</Link>
              </div>
            </>
          ) : (
            <ol className="home-steps">
              {steps.map(({ icon: Icon, title, text, to }) => (
                <li key={title}>
                  <Link to={to} className="home-path-link">
                    <span className="home-step-icon"><Icon size={19} stroke={1.65} aria-hidden="true" /></span>
                    <div><h3>{title}</h3><p>{text}</p></div>
                  </Link>
                </li>
              ))}
            </ol>
          )}
        </section>

        <section className="home-feature home-panel">
          {hasData && (
            <section className="home-group">
              <div className="home-section-heading">
                <h2>最近文档</h2><Link to="/documents">打开知识库</Link>
              </div>
              {latestDocument ? (
                <ul className="home-list">
                  {documentLinks.map((item) => <li key={item.to}><HomeRow to={item.to} icon={item.icon}>{item.title}</HomeRow></li>)}
                </ul>
              ) : documents ? (
                <Link to="/documents?upload=1" className="home-upload">
                  <span className="home-step-icon"><IconUpload size={19} aria-hidden="true" /></span>
                  <span><strong>添加第一篇文档</strong><small>点击选择文件，或前往知识库拖入资料。</small></span>
                  <IconArrowRight className="home-arrow" size={16} aria-hidden="true" />
                </Link>
              ) : (
                <p className="home-muted" role="status">{documentsUnavailable ? "暂时无法读取文档，可在知识库中重试。" : "正在读取文档…"}</p>
              )}
            </section>
          )}
          <section className="home-group">
            <h2>提问示例</h2>
            <ol className="home-questions">
              {homeQuestions.map(({ id, text }) => (
                <li key={id}>
                  <HomeRow className="home-question" to={"/chat?example=" + id} icon={<IconMessageCircle size={18} aria-hidden="true" />}>
                    {text}
                  </HomeRow>
                </li>
              ))}
            </ol>
          </section>
        </section>

        <aside className="home-aside home-panel">
          {hasData && (
            <section className="home-overview">
              <div className="home-section-heading">
                <h2>当前论文</h2><Link to="/papers?new=1">新建论文</Link>
              </div>
              {currentPaper ? <PaperProgress paper={currentPaper} to={currentPaperTo} /> : <p className="home-muted">还没有论文草稿。</p>}
            </section>
          )}
          <figure className="home-quote">
            <blockquote>问渠那得清如许？<br />为有源头活水来。</blockquote>
            <figcaption>朱熹《观书有感·其一》</figcaption>
          </figure>
          {!hasData && (
            <div className="home-entry-links">
              <HomeRow to="/papers?new=1" icon={<IconFeather size={18} aria-hidden="true" />}>新建论文</HomeRow>
              <HomeRow to="/chat?new=1" icon={<IconMessageCircle size={18} aria-hidden="true" />}>直接提问</HomeRow>
            </div>
          )}
        </aside>
      </div>
    </div>
  );
}
