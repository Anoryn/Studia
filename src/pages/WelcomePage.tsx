import { Alert, Button, Loader } from "@mantine/core";
import {
  IconAlertCircle,
  IconArrowRight,
  IconLock,
  IconCheck,
  IconRefresh,
  IconSparkles,
  IconX,
} from "@tabler/icons-react";
import { useCallback, useState } from "react";
import { useNavigate } from "react-router-dom";
import BrandMark from "../components/BrandMark";
import { setupDetect, type ServiceStatus, type SetupDetect } from "../lib/api";

const ONBOARDED_KEY = "studia:onboarded";

type Step = "welcome" | "detecting" | "result";

function CheckRow({
  ok,
  title,
  detail,
}: {
  ok: boolean;
  title: string;
  detail?: string | null;
}) {
  return (
    <div className="ls-check-row">
      <span
        className="ls-soft"
        data-tone={ok ? "green" : "stone"}
        style={{ width: 26, height: 26, borderRadius: 8 }}
      >
        {ok ? <IconCheck size={14} stroke={2.6} /> : <IconX size={14} stroke={2.4} />}
      </span>
      <div style={{ minWidth: 0, flex: 1 }}>
        <div className="ls-check-row-title">{title}</div>
        {detail && <div className="ls-check-row-detail">{detail}</div>}
      </div>
    </div>
  );
}

function ServiceRow({ label, status }: { label: string; status: ServiceStatus }) {
  return (
    <CheckRow
      ok={status.reachable}
      title={`${label} · ${status.reachable ? "已连接" : "未连接"}`}
      detail={status.reachable ? undefined : "请检查本地模型服务或 OpenAI 兼容接口"}
    />
  );
}

const STEP_LIST: Step[] = ["welcome", "detecting", "result"];

/** 首启向导：欢迎 → 检测本机环境 → 给出下一步建议。 */
export default function WelcomePage() {
  const navigate = useNavigate();
  const [step, setStep] = useState<Step>("welcome");
  const [detect, setDetect] = useState<SetupDetect | null>(null);
  const [error, setError] = useState<string | null>(null);

  const runDetect = useCallback(async () => {
    setStep("detecting");
    setError(null);
    try {
      const result = await setupDetect();
      setDetect(result);
      setStep("result");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setStep("result");
    }
  }, []);

  const finish = () => {
    localStorage.setItem(ONBOARDED_KEY, "true");
    navigate("/", { replace: true });
  };

  const services = detect?.services;
  const allReachable =
    !!services && services.chat.reachable && services.embed.reachable && services.rerank.reachable;
  const models = detect?.models;
  const llama = detect?.llama;
  const gpu = detect?.gpu;

  return (
    <main className="ls-scroll introduction" data-step={step}>
      <header className="entry-head">
        <div className="wordmark"><BrandMark size={36} />Studia</div>
        <div className="entry-steps" aria-label={`第 ${STEP_LIST.indexOf(step) + 1} 步，共 3 步`}>
          {["欢迎", "环境检测", "检测结果"].map((label, index) => (
            <span key={label} aria-current={STEP_LIST[index] === step ? "step" : undefined}
              data-done={STEP_LIST.indexOf(step) > index}>
              <i>{STEP_LIST.indexOf(step) > index ? <IconCheck size={14} /> : index + 1}</i>
              <span>{label}</span>
            </span>
          ))}
        </div>
      </header>
      <div className="entry-body" aria-live="polite">
        {step === "welcome" && (
          <section className="book-cover">
            <h1>欢迎使用 <em>Studia</em></h1>
            <p>在自己的资料里找答案，让 AI 帮你整理论文与解答疑问。<br />引用可回看原文，资料始终留在本机。</p>
            <div className="entry-actions">
              <Button size="md" rightSection={<IconArrowRight size={18} />} onClick={() => void runDetect()}>
                开始检测本机环境
              </Button>
              <Button size="md" variant="default" onClick={finish}>跳过，直接进入</Button>
            </div>
            <div className="entry-note"><IconLock size={15} />资料与对话记录保存在本机</div>
          </section>
        )}

        {step === "detecting" && (
          <div className="detecting">
            <Loader size="md" />
            <div style={{ fontSize: 14, fontWeight: 600 }}>正在检测本机环境…</div>
            <div className="ls-muted">正在检查显卡、llama.cpp、模型文件与模型服务，大约几秒钟</div>
          </div>
        )}

        {step === "result" && (
          <div className="detect-result">
            <div>
              <h1 className="ls-title">
                {error ? "检测没有完成" : allReachable ? "环境就绪，可以开始学习了" : "模型服务尚未就绪"}
              </h1>
            </div>

            {error && (
              <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
                {error}
                <div style={{ fontSize: 12, marginTop: 4 }}>请确认 Studia 后端已启动后重试。</div>
              </Alert>
            )}

            {detect && (
              <>
                <div className="ls-detect-grid">
                  <div className="ls-detect-card">
                    <div className="ls-section-title" style={{ marginBottom: 10 }}>
                      显卡
                    </div>
                    {gpu?.available ? (
                      <CheckRow ok title="已检测到 NVIDIA 独立显卡" detail={`显存约 ${gpu.vramGb} GB · 可用于本地模型推理`} />
                    ) : (
                      <CheckRow
                        ok={false}
                        title="未检测到 NVIDIA 独立显卡"
                        detail="可以改用外部 OpenAI 兼容 API（推荐），或用 CPU 慢速运行"
                      />
                    )}
                  </div>

                  <div className="ls-detect-card">
                    <div className="ls-section-title" style={{ marginBottom: 10 }}>
                      llama.cpp
                    </div>
                    {llama?.found ? (
                      <CheckRow ok title="已找到 llama.cpp 可执行文件" detail="可用于启动本地模型服务" />
                    ) : (
                      <CheckRow
                        ok={false}
                        title="未检测到 llama.cpp"
                        detail="也可以使用已配置的 OpenAI 兼容接口"
                      />
                    )}
                    <div className="ls-muted" style={{ marginTop: 10 }}>
                      推荐三件套：对话模型 + 嵌入模型 + 重排模型，共约 8 GB
                    </div>
                  </div>
                </div>

                <div className="ls-detect-card">
                  <div className="ls-section-title" style={{ marginBottom: 10 }}>
                    模型文件
                  </div>
                  {models?.exists ? (
                    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                      <CheckRow ok={models.files.chat} title="对话模型" detail={models.files.chat ? "已就绪" : "未找到，可改用外部 API"} />
                      <CheckRow ok={models.files.embed} title="嵌入模型" detail={models.files.embed ? "已就绪" : "未找到，可改用外部 API"} />
                      <CheckRow ok={models.files.rerank} title="重排模型" detail={models.files.rerank ? "已就绪" : "未找到，可改用外部 API"} />
                    </div>
                  ) : (
                    <div className="ls-muted">
                      未在常见目录找到模型文件，也可以使用 OpenAI 兼容接口。
                    </div>
                  )}
                </div>

                {services && (
                  <div className="ls-detect-card">
                    <div className="ls-section-title" style={{ marginBottom: 10 }}>
                      模型服务
                    </div>
                    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                      <ServiceRow label="对话模型" status={services.chat} />
                      <ServiceRow label="嵌入模型" status={services.embed} />
                      <ServiceRow label="重排模型" status={services.rerank} />
                    </div>
                  </div>
                )}

                {!allReachable && (
                  <div className="ls-banner">
                    <IconAlertCircle size={17} />
                    <div className="ls-banner-body">
                      部分模型服务未连接。请先启动模型服务再重新检测，也可以先进入 Studia 使用其他功能。
                    </div>
                  </div>
                )}
              </>
            )}

            <div className="detect-actions">
              <div style={{ display: "flex", gap: 8 }}>
                <Button
                  variant="default"
                  leftSection={<IconRefresh size={15} stroke={1.9} />}
                  onClick={() => void runDetect()}
                >
                  重新检测
                </Button>
                <Button
                  variant="light"
                  leftSection={<IconSparkles size={15} stroke={1.9} />}
                  onClick={() => {
                    localStorage.setItem(ONBOARDED_KEY, "true");
                    navigate("/settings");
                  }}
                >
                  打开设置
                </Button>
              </div>
              <Button
                size="md"
                rightSection={<IconArrowRight size={16} />}
                onClick={finish}
              >
                {allReachable ? "开始使用" : "仍然进入"}
              </Button>
            </div>
          </div>
        )}
      </div>
    </main>
  );
}