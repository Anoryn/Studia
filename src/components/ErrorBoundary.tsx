import { Button } from "@mantine/core";
import { Component, type ErrorInfo, type ReactNode } from "react";

interface ErrorBoundaryProps {
  children: ReactNode;
  /** 路由标识（pathname + search）：变化时自动清除错误态，切换到别的页面即可恢复。 */
  resetKey?: string;
}

interface ErrorBoundaryState {
  error: Error | null;
}

/**
 * 页面级错误边界：渲染异常时显示可恢复的错误卡片，而不是整窗白屏。
 * 只包住内容区（侧栏、抽屉仍在），数据都在本地 SQLite 里，重试或重新加载不会丢数据。
 */
export default class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("[ui] page render failed", error, info.componentStack);
  }

  componentDidUpdate(previous: ErrorBoundaryProps) {
    if (previous.resetKey !== this.props.resetKey && this.state.error !== null) {
      this.setState({ error: null });
    }
  }

  render() {
    const { error } = this.state;
    if (error === null) return this.props.children;

    return (
      <div className="ls-page">
        <div className="ls-page-inner">
          <section
            className="ls-card ls-card-pad"
            style={{ maxWidth: 560, margin: "40px auto 0", display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 10 }}
          >
            <div className="ls-title" style={{ fontSize: 18 }}>
              这个页面出错了
            </div>
            <div className="ls-desc">
              界面渲染遇到异常，详细信息已输出到控制台。知识库与学习数据不受影响，可以重试或重新加载应用。
            </div>
            <pre
              style={{
                width: "100%",
                margin: 0,
                padding: "10px 12px",
                borderRadius: 8,
                background: "var(--surface-2)",
                border: "1px solid var(--line)",
                color: "var(--ink-2)",
                fontSize: 12,
                lineHeight: 1.6,
                whiteSpace: "pre-wrap",
                wordBreak: "break-word",
                maxHeight: 160,
                overflow: "auto",
              }}
            >
              {error.message || String(error)}
            </pre>
            <div style={{ display: "flex", gap: 8 }}>
              <Button variant="default" size="compact-sm" onClick={() => this.setState({ error: null })}>
                重试
              </Button>
              <Button size="compact-sm" onClick={() => window.location.reload()}>
                重新加载
              </Button>
            </div>
          </section>
        </div>
      </div>
    );
  }
}