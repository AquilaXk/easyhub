'use strict';

/**
 * Canonical resolver for the EasyHub data dir.
 *
 * Resolution order:
 *   1. EASYHUB_DATA_DIR
 *   2. <EASYHUB_HOME|~/.easyhub>/data
 */

const path = require('node:path');
const os = require('node:os');

function easyhubHome() {
  return process.env.EASYHUB_HOME || path.join(os.homedir(), '.easyhub');
}

function resolvePluginData() {
  return process.env.EASYHUB_DATA_DIR || path.join(easyhubHome(), 'data');
}

module.exports = { resolvePluginData };
