<script setup lang="ts">
import type { DiagnosticEvent } from "../api";
import { date, messages } from "../messages";
defineProps<{ events: DiagnosticEvent[] }>();
const fields = [
  "category",
  "action",
  "component",
  "outcome",
  "code",
  "errorType",
  "scriptLine",
  "scriptColumn",
  "durationMs",
  "httpStatus",
  "stage",
] as const;
</script>
<template>
  <h3>{{ messages.events }} · {{ events.length }}</h3>
  <details v-for="(event, index) in events" :key="index">
    <summary>
      {{ event.event }} · {{ event.level }}
      <small>{{ date(event.occurredAt) }}</small>
    </summary>
    <dl class="facts">
      <template v-for="field in fields" :key="field">
        <template v-if="event[field] != null">
          <dt>{{ messages[field] }}</dt>
          <dd>{{ event[field] }}</dd>
        </template>
      </template>
    </dl>
  </details>
</template>
