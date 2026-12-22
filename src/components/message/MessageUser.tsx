export interface MessageUserProps {
  text: string;
  /** 随问题附带的图片（JPEG Data URL）。 */
  image?: string;
}

/** 用户气泡：右对齐浅灰气泡，圆角 16 右下角 4；附图时图片在文字上方。 */
export default function MessageUser({ text, image }: MessageUserProps) {
  return (
    <div className="ls-msg ls-msg-user-row">
      <div className="ls-bubble-user">
        {image !== undefined && (
          <img className="ls-bubble-image" src={image} alt="用户提交的图片" />
        )}
        {text}
      </div>
    </div>
  );
}