<script setup lang="ts">
import type { AccountDetail } from "../api";
import { bytes, messages } from "../messages";
defineProps<{ account: AccountDetail }>();
</script>
<template>
  <h3>{{ account.email }}</h3>
  <code>{{ messages.accountId }} · {{ account.id }}</code>
  <dl class="stats">
    <div>
      <dt>{{ messages.sessions }}</dt>
      <dd>{{ account.sessions.toLocaleString("en") }}</dd>
    </div>
    <div>
      <dt>{{ messages.devices }}</dt>
      <dd>{{ account.devices.toLocaleString("en") }}</dd>
    </div>
    <div>
      <dt>{{ messages.copies }}</dt>
      <dd>{{ account.activeCopies.toLocaleString("en") }}</dd>
    </div>
  </dl>
  <h3>{{ messages.storage }}</h3>
  <meter
    v-if="account.limitBytes > 0"
    :aria-label="messages.usage"
    min="0"
    :max="account.limitBytes"
    :value="account.usedBytes"
  ></meter>
  <dl class="facts storage">
    <dt>{{ messages.usage }}</dt>
    <dd>{{ bytes(account.usedBytes) }}</dd>
    <dt>{{ messages.staged }}</dt>
    <dd>{{ bytes(account.stagedBytes) }}</dd>
    <dt>{{ messages.limit }}</dt>
    <dd>{{ bytes(account.limitBytes) }}</dd>
  </dl>
</template>
