import { useState } from "react";

export function BlurIp({
  value,
  className,
}: {
  value: string;
  className?: string;
}) {
  const [shown, setShown] = useState(false);
  return (
    <span
      role="button"
      tabIndex={0}
      className={`ip-blur ${shown ? "shown" : ""} ${className ?? ""}`.trim()}
      onClick={(e) => {
        e.stopPropagation();
        setShown((v) => !v);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          setShown((v) => !v);
        }
      }}
      title={shown ? "Скрыть адрес сервера" : "Показать адрес сервера"}
    >
      {value}
    </span>
  );
}
