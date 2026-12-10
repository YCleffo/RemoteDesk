<script setup lang="ts" generic="Value extends string">
import SolarIcon from './SolarIcon.vue'

defineOptions({ inheritAttrs: false })
const value = defineModel<Value>({ required: true })
</script>

<template>
  <span class="select-control">
    <select v-model="value" v-bind="$attrs"><slot /></select>
    <SolarIcon name="chevron" />
  </span>
</template>
