package main

import (
	"os"

	"github.com/grafana/grafana-plugin-sdk-go/backend/datasource"
	"github.com/grafana/grafana-plugin-sdk-go/backend/log"

	"github.com/magpiedb/magpie/integrations/grafana-datasource/pkg/plugin"
)

func main() {
	// Serves Grafana's calls (queries, health checks, resources) until Grafana stops the process. One Datasource is
	// made per configured data source, and made again when its settings change.
	if err := datasource.Manage(plugin.PluginID, plugin.NewDatasource, datasource.ManageOpts{}); err != nil {
		log.DefaultLogger.Error(err.Error())
		os.Exit(1)
	}
}
