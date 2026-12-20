"use client";
import { useParams } from "next/navigation";
import { useCapabilities, useJob } from "@/lib/queries";
import { ErrorBox, Loading } from "../../../../ui";
import { CounterexampleLab } from "../../../../components/Witness";

/** Route segment values may arrive percent-encoded (ids contain ':' and '@'). */
function decode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

export default function Witness() {
  const { id, obligation } = useParams<{ id: string; obligation: string }>();
  const q = useJob(id);
  const caps = useCapabilities();
  if (!q.data) return <><ErrorBox error={q.error} />{!q.error && <Loading />}</>;
  const ids: string[] = (q.data.result?.report?.results ?? []).map((r: { id: string }) => r.id);
  const ob = ids.includes(obligation) ? obligation : decode(obligation);
  return <CounterexampleLab job={q.data} obligationId={ob} caps={caps.data} />;
}
