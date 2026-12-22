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
    description: "先检索本地知识库再作答，每个结论都标注引用，点开即可核对原文",
  },
  diagnosis: {
    title: "学习诊断",
    description: "结合学习计划、打卡记录与薄弱点生成阶段诊断报告，给出下一阶段的重点建议",
  },
};

/** AI 助手：答疑与学习诊断共用同一页面，由侧栏在「智能答疑 / 学习诊断」之间切换（?tab=qa|diagnosis）。 */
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