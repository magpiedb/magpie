import { DataSourcePlugin } from '@grafana/data';

import { ConfigEditor } from './components/ConfigEditor';
import { QueryEditor } from './components/QueryEditor';
import { DataSource } from './datasource';
import { MagpieOptions, MagpieQuery, MagpieSecureOptions } from './types';

export const plugin = new DataSourcePlugin<DataSource, MagpieQuery, MagpieOptions, MagpieSecureOptions>(DataSource)
  .setConfigEditor(ConfigEditor)
  .setQueryEditor(QueryEditor);
