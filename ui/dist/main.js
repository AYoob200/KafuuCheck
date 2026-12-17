import { createStore } from './core/store.js';
import { combineReducers } from './core/reducer.js';
import { modalReducer } from './features/modal/slice.js';
import { workspaceReducer } from './features/workspace/slice.js';
import { endpointsReducer } from './features/endpoints/slice.js';
import { authReducer } from './features/auth/slice.js';
import { consoleReducer } from './features/console/slice.js';
import { historyReducer } from './features/history/slice.js';
import { shareReducer } from './features/share/slice.js';
import { dataflowReducer } from './features/dataflow/slice.js';

import { mountModalFeature } from './features/modal/view.js';
import { mountWorkspaceFeature } from './features/workspace/view.js';
import { initWorkspace } from './features/workspace/actions.js';
import { mountEndpointsFeature } from './features/endpoints/view.js';
import { mountAuthFeature } from './features/auth/view.js';
import { mountSchemasFeature } from './features/schemas/view.js';
import { mountConsoleFeature } from './features/console/view.js';
import { mountHistoryFeature } from './features/history/view.js';
import { mountShareFeature } from './features/share/view.js';
import { mountDataFlowFeature } from './features/dataflow/view.js';

const rootReducer = combineReducers({
  modal: modalReducer,
  workspace: workspaceReducer,
  endpoints: endpointsReducer,
  auth: authReducer,
  console: consoleReducer,
  history: historyReducer,
  share: shareReducer,
  dataflow: dataflowReducer,
});

document.addEventListener('DOMContentLoaded', () => {
  const store = createStore(rootReducer);
  mountModalFeature(store);
  mountWorkspaceFeature(store);
  mountEndpointsFeature(store);
  mountAuthFeature(store);
  mountSchemasFeature(store);
  mountConsoleFeature(store);
  mountHistoryFeature(store);
  mountShareFeature(store);
  mountDataFlowFeature(store);
  store.dispatch(initWorkspace());
});
