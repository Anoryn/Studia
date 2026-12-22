import { useSearchParams } from "react-router-dom";
import PageShell from "../components/PageShell";
import DiagnosisPage from "./DiagnosisPage";
import QaPage from "./QaPage";

type AssistantTab = "qa" | "diagnosis";

export interface AssistantPageProps {
  initialTab?: AssistantTab;
}

const COPY: Record<AssistantTab, { title: string; description: string }> = {
  qa: {
    title: "智能答疑",
    description: "围绕一个知识点连续追问，回答下方可查看相关资料。",
  },
  diagnosis: {
    title: "学习诊断",
    description: "回看一段时间的学习记录，找出接下来需要巩固的内容。",
  },
};

/** AI 助手：答疑与学习诊断共用同一页面，由顶栏在「智能答疑 / 学习诊断」之间切换（?tab=qa|diagnosis）。 */
export default function AssistantPage({ initialTab = "qa" }: AssistantPageProps) {
  const [params] = useSearchParams();
  const tabParam = params.get("tab");
  const tab: AssistantTab =
    tabParam === "diagnosis" || tabParam === "qa" ? tabParam : initialTab;
  const copy = COPY[tab];

  return (
    <PageShell title={copy.title} description={copy.description}>
      {tab === "qa" ? <QaPage /> : <DiagnosisPage />}
    </PageShell>
  );
}