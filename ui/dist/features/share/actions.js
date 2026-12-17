import { rpcCall } from '../../core/rpc.js';
import { setShareError, setShareLoading, setShareStatus } from './slice.js';

export function fetchShareStatus() {
  return async (dispatch) => {
    try {
      const status = await rpcCall('share/status', {});
      dispatch(setShareStatus(status || { active: false }));
    } catch (_) {
      /* ignore when unauthenticated or offline */
    }
  };
}

export function startShare(opts) {
  return async (dispatch) => {
    dispatch(setShareLoading(true));
    try {
      const status = await rpcCall('share/start', opts);
      dispatch(setShareStatus(status));
      return true;
    } catch (err) {
      dispatch(setShareError(err.message));
      return false;
    }
  };
}

export function stopShare() {
  return async (dispatch) => {
    dispatch(setShareLoading(true));
    try {
      await rpcCall('share/stop', {});
      dispatch(setShareStatus({ active: false }));
      return true;
    } catch (err) {
      dispatch(setShareError(err.message));
      return false;
    }
  };
}
