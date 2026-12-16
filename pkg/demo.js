const { EDMSClient } = require("./dist");

async function main() {
  const edms = new EDMSClient("http://127.0.0.1:3000");

  try {
    const result = await edms.test({
      endpoint_str: "https://jsonplaceholder.typicode.com/todos/1",
      method: "GET",
      annotation: "Node.js package demo"
    });

    console.log("EDMS Result:");
    console.log(result);
  } catch (error) {
    console.error("Error:", error.message);
  }
}

main();