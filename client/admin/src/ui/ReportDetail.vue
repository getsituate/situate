<script setup lang="ts">
import type { ReportDetail } from "../api";
import { date, messages } from "../messages";
import Events from "./DiagnosticEvents.vue";
defineProps<{ report: ReportDetail }>();
</script>
<template>
  <dl class="facts">
    <dt>{{ messages.received }}</dt>
    <dd>{{ date(report.receivedAt) }}</dd>
    <dt>{{ messages.platform }}</dt>
    <dd>{{ report.details.platform }} {{ report.details.platformVersion }}</dd>
    <dt>{{ messages.version }}</dt>
    <dd>{{ report.details.appVersion }}</dd>
    <dt>{{ messages.architecture }}</dt>
    <dd>{{ report.details.architecture }}</dd>
    <dt>{{ messages.id }}</dt>
    <dd>
      <code>{{ report.id }}</code>
    </dd>
  </dl>
  <h3>{{ messages.description }}</h3>
  <p
    class="description"
    dir="auto"
    :tabindex="report.description ? 0 : undefined"
  >
    {{ report.description?.trim() || messages.noDescription }}
  </p>
  <h3>{{ messages.incidents }} · {{ report.details.incidents.length }}</h3>
  <details v-for="(incident, index) in report.details.incidents" :key="index">
    <summary>
      {{ incident.code }} <small>{{ date(incident.occurredAt) }}</small>
    </summary>
    <dl class="facts">
      <dt>{{ messages.source }}</dt>
      <dd>{{ incident.source }}</dd>
      <dt>{{ messages.count }}</dt>
      <dd>{{ incident.count }}</dd>
      <dt>{{ messages.version }}</dt>
      <dd>{{ incident.appVersion }}</dd>
    </dl>
    <Events :events="incident.events" />
  </details>
  <Events :events="report.details.events" />
</template>
