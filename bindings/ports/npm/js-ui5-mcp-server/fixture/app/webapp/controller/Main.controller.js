sap.ui.define(["sap/ui/core/mvc/Controller", "sap/m/MessageToast"], function (Controller, MessageToast) {
	"use strict";
	return Controller.extend("com.fixture.app.controller.Main", {
		onPress: function () {
			var core = sap.ui.getCore();
			MessageToast.show("Hello " + core.getConfiguration().getLanguage());
		}
	});
});
