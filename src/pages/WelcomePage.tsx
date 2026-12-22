import { Alert, Button, Loader } from "@mantine/core";
import {
  IconAlertCircle,
  IconArrowRight,
  IconBook2,
  IconCheck,
  IconRefresh,
  IconRepeat,
  IconSparkles,
  IconX,
} from "@tabler/icons-react";
import { useCallback, useState, type ReactNode } from "react";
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

function FeatureRow({
  icon,
  title,
  detail,
}: {
  icon: ReactNode;
  title: string;
  detail: string;
}) {
  return (
    <div className="ls-check-row">
      <span className="ls-soft" data-tone="brand" style={{ width: 30, height: 30 }}>
        {icon}
      </span>
      <div style={{ minWidth: 0, flex: 1 }}>
        <div className="ls-check-row-title">{title}</div>
        <div className="ls-check-row-detail">{detail}</div>
      </div>
    </div>
  );
}

function ServiceRow({ label, status }: { label: string; status: ServiceStatus }) {
  return (
    <CheckRow
      ok={status.reachable}
      title={`${label} · ${status.reachable ? "已连接" : "未连接"}`}
      detail={status.reachable ? undefined : "可在设置中改用外部 OpenAI 兼容 API"}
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
    <div className="ls-welcome">
      <div className="ls-wizard-card">
        <div className="ls-wizard-top">
          <div style={{ display: "flex", alignItems: "center", gap: 9 }}>
            <BrandMark size={28} />
            <span style={{ fontSize: 14.5, fontWeight: 700, letterSpacing: "-0.015em" }}>Studia</span>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            {STEP_LIST.map((item) => (
              <span
                key={item}
                className="ls-wizard-dot"
                data-active={step === item ? "true" : "false"}
                data-done={STEP_LIST.indexOf(step) > STEP_LIST.indexOf(item) ? "true" : "false"}
              />
            ))}
          </div>
        </div>

        {step === "welcome" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 18 }}>
            <div>
              <div className="ls-wizard-title" style={{ marginTop: 0 }}>
                欢迎使用 Studia
              </div>
              <div className="ls-wizard-sub">
                一个完全跑在你自己电脑上的 AI 学习工作台——本地知识库问答、学习计划、错题本、复习提醒、AI 答疑与学习诊断，数据只存在本机。
              </div>
            </div>

            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <FeatureRow
                icon={<IconBook2 size={16} stroke={1.9} />}
                title="本地知识库问答"
                detail="上传 PDF / Word / PPT / Excel / TXT / MD，切块、嵌入、混合检索与重排，回答带引用来源"
              />
              <FeatureRow
                icon={<IconRepeat size={16} stroke={1.9} />}
                title="学习闭环"
                detail="计划 → 每日打卡 → 薄弱点 → 错题本 → 复习 → AI 学习诊断"
              />
              <FeatureRow
                icon={<IconSparkles size={16} stroke={1.9} />}
                title="自带模型或接外部 API"
                detail="复用本机 llama.cpp 三服务，也可以在设置里换成任意 OpenAI 兼容 API"
              />
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginTop: 4 }}>
              <Button variant="subtle" onClick={finish}>
                跳过，直接进入
              </Button>
              <Button size="md" rightSection={<IconArrowRight size={16} />} onClick={() => void runDetect()}>
                开始检测本机环境
              </Button>
            </div>
          </div>
        )}

        {step === "detecting" && (
          <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 10, padding: "44px 0" }}>
            <Loader size="md" />
            <div style={{ fontSize: 14, fontWeight: 600 }}>正在检测本机环境…</div>
            <div className="ls-muted">正在检查显卡、llama.cpp、模型文件与模型服务，大约几秒钟</div>
          </div>
        )}

        {step === "result" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
            <div>
              <div className="ls-wizard-title" style={{ marginTop: 0 }}>
                {error ? "检测没有完成" : allReachable ? "环境就绪，可以开始学习了" : "还差一点就能开始"}
              </div>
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
                        detail="不影响使用：在设置里指向外部 OpenAI 兼容 API 即可"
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
                      <CheckRow ok={models.files.chat} title="对话模型" detail={models.files.chat ? "已就绪" : "未找到，可通过设置改用外部 API"} />
                      <CheckRow ok={models.files.embed} title="嵌入模型" detail={models.files.embed ? "已就绪" : "未找到，可通过设置改用外部 API"} />
                      <CheckRow ok={models.files.rerank} title="重排模型" detail={models.files.rerank ? "已就绪" : "未找到，可通过设置改用外部 API"} />
                    </div>
                  ) : (
                    <div className="ls-muted">
                      未在常见目录找到模型文件。可以在设置里改用外部 OpenAI 兼容 API 直接开始。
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
                      有模型服务未连接：可以在「设置 → 模型与 API」里改成外部 OpenAI 兼容 API，或先启动本机模型服务后再重新检测。
                    </div>
                  </div>
                )}
              </>
            )}

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginTop: 4, gap: 10, flexWrap: "wrap" }}>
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
                  去设置模型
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
      <div className="ls-welcome-foot">所有数据仅保存在本机 · 设置可在右上角头像菜单里随时修改</div>
    </div>
  );
}