<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, shallowRef } from "vue";
import {
  api,
  type Page,
  type ReportSummary,
  type AccountSummary,
  type AccountDetail,
  type ReportDetail,
} from "./api";
import { messages, date, status, problem } from "./messages";
import Report from "./ui/ReportDetail.vue";
import Account from "./ui/AccountDetail.vue";
import ReportTokens from "./ReportTokens.vue";

const emit = defineEmits<{ expired: []; unverified: [] }>();
type Area = "reports" | "accounts";
const area = ref<Area>("reports");
const showTokens = ref(false);
const query = ref("");
const page = shallowRef<Page<ReportSummary | AccountSummary>>();
const cursors = ref<(string | null)[]>([null]);
const failure = ref<unknown>();
const dialog = ref<HTMLDialogElement>();
const heading = ref<HTMLElement>();
const detail = shallowRef<ReportDetail | AccountDetail>();
const detailError = ref<unknown>();
const selected = ref("");
let revision = 0;
let disposed = false;

async function load(target: Area, history: (string | null)[] = [null]) {
  const current = ++revision;
  if (area.value !== target) query.value = "";
  area.value = target;
  failure.value = null;
  selected.value = "";
  page.value = undefined;
  cursors.value = history;
  await nextTick();
  heading.value?.focus();
  try {
    const result = await api[target](history.at(-1));
    if (current === revision) page.value = result;
  } catch (error) {
    if (status(error) === 401 || status(error) === 404) emit("expired");
    else if (current === revision) failure.value = error;
  }
}
function dismiss() {
  dialog.value?.close();
  revision++;
  detail.value = undefined;
  detailError.value = null;
}
async function open(key: string) {
  const current = ++revision;
  selected.value = key;
  detail.value = undefined;
  detailError.value = null;
  dialog.value?.showModal();
  if (dialog.value) dialog.value.scrollTop = 0;
  try {
    const result =
      area.value === "reports" ? await api.report(key) : await api.account(key);
    if (current === revision) detail.value = result;
  } catch (error) {
    if (status(error) === 401) return emit("expired");
    // A disabled portal and a missing record both return 404.
    if (!disposed && status(error) === 404) {
      try {
        await api.session();
      } catch (failure) {
        if (disposed) return;
        if (status(failure) === 401 || status(failure) === 404)
          return emit("expired");
        return emit("unverified");
      }
    }
    if (current === revision) detailError.value = error;
  }
}
onMounted(() => load("reports"));
onBeforeUnmount(() => {
  disposed = true;
  revision++;
});
</script>
<template>
  <nav>
    <button
      v-for="name in ['reports', 'accounts'] as const"
      :key="name"
      :aria-current="area === name ? 'page' : undefined"
      @click="load(name)"
    >
      {{ messages[name] }}
    </button>
  </nav>
  <div class="bar">
    <h1 ref="heading" tabindex="-1">{{ messages[area] }}</h1>
    <div class="actions">
      <button aria-haspopup="dialog" @click="showTokens = true">
        {{ messages.tokens }}
      </button>
      <button
        class="subtle"
        :aria-label="messages.refresh"
        :title="messages.refresh"
        @click="load(area)"
      >
        <svg
          width="18"
          height="18"
          viewBox="0 0 20 20"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          aria-hidden="true"
        >
          <path d="M17 3v5h-5M17 8a7 7 0 1 0 0 4" /></svg
        ><span>{{ messages.refresh }}</span>
      </button>
    </div>
  </div>
  <ReportTokens
    v-if="showTokens"
    @close="showTokens = false"
    @expired="emit('expired')"
  />
  <form
    v-if="area === 'accounts'"
    class="search"
    role="search"
    autocomplete="off"
    @submit.prevent="open(query.trim())"
  >
    <label
      >{{ messages.query
      }}<input
        v-model="query"
        required
        pattern=".*\S.*"
        type="search"
        spellcheck="false"
        autocomplete="off"
        autocapitalize="none"
        :disabled="!page && !failure"
    /></label>
    <button type="submit" class="primary" :disabled="!page && !failure">
      {{ messages.search }}
    </button>
  </form>
  <section class="panel directory">
    <div v-if="failure" class="empty">
      <h2>{{ messages.error }}</h2>
      <p role="alert">{{ problem(failure) }}</p>
      <button class="primary" @click="load(area, cursors)">
        {{ messages.retry }}
      </button>
    </div>
    <p v-else-if="!page" class="empty" role="status">{{ messages.loading }}</p>
    <p v-else-if="!page.items.length" class="empty" role="status">
      {{
        cursors.length > 1
          ? messages.end
          : area === "reports"
            ? messages.emptyReports
            : messages.emptyAccounts
      }}
    </p>
    <template v-else>
      <div class="row labels" :class="area" aria-hidden="true">
        <template v-if="area === 'reports'"
          ><span>{{ messages.received }}</span
          ><span>{{ messages.platform }}</span
          ><span>{{ messages.version }}</span
          ><span>{{ messages.id }}</span></template
        >
        <template v-else
          ><span>{{ messages.email }}</span
          ><span>{{ messages.accountId }}</span></template
        >
      </div>
      <ul>
        <li v-for="item in page.items" :key="item.id">
          <button
            class="row"
            :class="area"
            :aria-current="selected === item.id ? 'true' : undefined"
            aria-haspopup="dialog"
            @click="open(item.id)"
          >
            <template v-if="'receivedAt' in item">
              <strong
                ><span class="sr">{{ messages.received }}</span>
                {{ date(item.receivedAt) }}</strong
              >
              <span
                ><span class="sr">{{ messages.platform }}</span>
                {{ item.platform }}</span
              >
              <span
                ><span class="sr">{{ messages.version }}</span>
                {{ item.appVersion }}</span
              >
            </template>
            <strong v-else>{{ item.maskedEmail }}</strong>
            <code
              ><span class="sr">{{
                area === "reports" ? messages.id : messages.accountId
              }}</span>
              {{ item.id }}</code
            >
            <svg
              width="18"
              height="18"
              viewBox="0 0 20 20"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              aria-hidden="true"
            >
              <path d="m7 4 6 6-6 6" />
            </svg>
          </button>
        </li>
      </ul>
    </template>
  </section>
  <div v-if="cursors.length > 1 || page?.next" class="pager">
    <button
      :disabled="cursors.length === 1"
      @click="load(area, cursors.slice(0, -1))"
    >
      {{ messages.previous }}
    </button>
    <span role="status">{{ messages.page }} {{ cursors.length }}</span>
    <button
      :disabled="!page?.next"
      @click="page?.next && load(area, [...cursors, page.next])"
    >
      {{ messages.next }}
    </button>
  </div>
  <dialog
    ref="dialog"
    aria-labelledby="detail-heading"
    @cancel.prevent="dismiss"
  >
    <div class="bar">
      <h2 id="detail-heading">
        {{
          detailError && status(detailError) !== 404
            ? messages.error
            : area === "reports"
              ? messages.report
              : messages.account
        }}
      </h2>
      <button autofocus @click="dismiss">{{ messages.close }}</button>
    </div>
    <div class="content">
      <p v-if="detailError" role="alert">
        {{
          status(detailError) === 404
            ? area === "reports"
              ? messages.missing
              : messages.none
            : problem(detailError)
        }}
      </p>
      <p v-else-if="!detail" role="status">{{ messages.loading }}</p>
      <Report v-else-if="'details' in detail" :report="detail" />
      <Account v-else :account="detail" />
    </div>
  </dialog>
</template>
