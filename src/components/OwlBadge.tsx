import owlDev from "../assets/owl-dev.png";
import owlProd from "../assets/owl-prod.png";
import owlUnknown from "../assets/owl-unknown.png";
import owlError from "../assets/owl-error.png";
import type { EnvLevel } from "../types";

const OWL_ICONS: Record<EnvLevel, string> = {
  dev: owlDev,
  prod: owlProd,
  unknown: owlUnknown,
  error: owlError,
};

interface OwlBadgeProps {
  level: EnvLevel;
  size?: number;
  className?: string;
}

export function OwlBadge({ level, size = 18, className = "" }: OwlBadgeProps) {
  return (
    <img
      src={OWL_ICONS[level]}
      alt=""
      aria-hidden="true"
      width={size}
      height={size}
      draggable={false}
      style={{ width: size, height: size }}
      className={`shrink-0 rounded-[4px] select-none object-contain shadow-[0_1px_2px_rgba(12,41,126,0.14)] dark:shadow-[0_1px_3px_rgba(0,0,0,0.45)] ${
        level === "prod" ? "ring-1 ring-rose-500/40" : ""
      } ${className}`}
    />
  );
}
