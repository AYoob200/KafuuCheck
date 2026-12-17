import { rpcCall } from '../../core/rpc.js';
import { refreshHistory } from '../history/actions.js';
import { executeError, executeStart, executeSuccess } from './slice.js';

export function executeEndpoint(req) {
  return async (dispatch) => {
    dispatch(executeStart());
    try {
      const res = await rpcCall('http/execute', req);
      dispatch(executeSuccess(res));
      dispatch(refreshHistory());
    } catch (err) {
      dispatch(executeError(err.message));
    }
  };
}
