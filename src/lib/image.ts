/** 图片提问工具：校验格式，压缩到适合视觉模型的长边与体积后转成 JPEG Data URL。 */

const ACCEPTED_TYPES = ["image/png", "image/jpeg", "image/webp"];
const MAX_INPUT_BYTES = 20 * 1024 * 1024;
const MAX_SIDE = 1280;
const JPEG_QUALITY = 0.82;

export function isSupportedImage(file: File): boolean {
  return ACCEPTED_TYPES.includes(file.type.toLowerCase());
}

export async function fileToImageDataUrl(file: File): Promise<string> {
  if (!isSupportedImage(file)) {
    throw new Error("仅支持 PNG / JPEG / WebP 图片");
  }
  if (file.size > MAX_INPUT_BYTES) {
    throw new Error("图片超过 20 MB，请压缩后再试");
  }

  const bitmap = await createImageBitmap(file);
  try {
    const scale = Math.min(1, MAX_SIDE / Math.max(bitmap.width, bitmap.height));
    const width = Math.max(1, Math.round(bitmap.width * scale));
    const height = Math.max(1, Math.round(bitmap.height * scale));
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (ctx === null) throw new Error("无法创建画布处理图片");
    // 透明 PNG（如公式截图）铺白底，避免转 JPEG 后透明区域变黑。
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, width, height);
    ctx.drawImage(bitmap, 0, 0, width, height);
    return canvas.toDataURL("image/jpeg", JPEG_QUALITY);
  } finally {
    bitmap.close();
  }
}