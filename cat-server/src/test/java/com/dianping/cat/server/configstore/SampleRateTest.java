package com.dianping.cat.server.configstore;

import com.dianping.cat.server.config.CatProperties;
import com.fasterxml.jackson.databind.ObjectMapper;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.boot.test.autoconfigure.web.servlet.AutoConfigureMockMvc;
import org.springframework.boot.test.context.SpringBootTest;
import org.springframework.http.MediaType;
import org.springframework.test.context.ActiveProfiles;
import org.springframework.test.web.servlet.MockMvc;

import static org.hamcrest.Matchers.containsString;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.get;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.put;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.content;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.jsonPath;

@SpringBootTest
@AutoConfigureMockMvc
@ActiveProfiles("test")
class SampleRateTest {
	@Autowired
	private MockMvc mvc;
	@Autowired
	private CatConfigMapper mapper;
	@Autowired
	private ObjectMapper objectMapper;

	@ParameterizedTest
	@ValueSource(strings = { "0", "-1", "1.1", "1e-20", "\"abc\"", "\"\"", "\"NaN\"" })
	void rejectInvalidSample(String sample) throws Exception {
		mvc.perform(put("/api/config").contentType(MediaType.APPLICATION_JSON).content("{\"advertiseIp\":\"10.9.9.9\",\"sample\":" + sample + "}")).andExpect(jsonPath("$.code").value(1)).andExpect(jsonPath("$.message", containsString("采样率")));
		mvc.perform(get("/cat/s/router?op=json")).andExpect(content().string(containsString("\"sample\":\"1.0\""))).andExpect(content().string(containsString("127.0.0.1")));
	}

	@Test
	void acceptValidSample() throws Exception {
		mvc.perform(put("/api/config").contentType(MediaType.APPLICATION_JSON).content("{\"sample\":\"0.5\"}")).andExpect(jsonPath("$.code").value(0)).andExpect(jsonPath("$.data.sample").value(0.5));
		mvc.perform(put("/api/config").contentType(MediaType.APPLICATION_JSON).content("{\"sample\":1}")).andExpect(jsonPath("$.code").value(0));
	}

	@Test
	void ignoreInvalidStoredSample() {
		mapper.delete(null);
		CatConfig config = new CatConfig();
		config.setName("runtime");
		config.setContent("{\"sample\":0,\"longTransactionMs\":700}");
		mapper.insert(config);
		CatProperties properties = new CatProperties();
		new RuntimeConfigService(mapper, properties, objectMapper).load();
		mapper.delete(null);
		assertEquals(1.0d, properties.getSample());
		assertEquals(700, properties.getLongTransactionMs());
	}
}
