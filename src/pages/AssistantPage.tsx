import PageShell from "../components/PageShell";
import QaPage from "./QaPage";

/** AI 助手：围绕知识库进行连续答疑。 */
export default function AssistantPage() {
  return (
    <PageShell title="智能答疑" description="围绕一个知识点连续追问，回答下方可查看相关资料。">
      <QaPage />
    </PageShell>
  );
}
